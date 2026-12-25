//! The conversation as it is shown, and what is to be done with it. No IO: the
//! caller owns the Link and passes its events here.

use std::collections::{HashMap, VecDeque};

use ferrite_mcp::{policy, tools};
use serde::Serialize;
use serde_json::{json, Value};

use super::acp::{Browser, Command, Event, Permission, Verdict, BROWSER};
use super::question::{self, Page};
use super::redact::Redactor;
use crate::i18n::{tf, tr};
use crate::settings::AgentApproval;

/// The longest answer kept, in characters.
const MAX_ANSWER: usize = 400_000;

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Entry {
    You {
        text: String,
        /// Title or URL of the page sent along.
        page: Option<String>,
        /// The whole prompt.
        #[serde(skip)]
        sent: String,
    },
    Agent {
        text: String,
    },
    Tool {
        title: String,
        failed: bool,
    },
    Note {
        text: String,
    },
    Problem {
        text: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// Nothing is connected.
    #[default]
    Off,
    Connecting,
    Ready,
    Working,
}

/// What the caller of `ask` must do.
#[derive(Debug, Clone)]
pub enum Do {
    Connect,
    Send(Command),
}

/// What the agent's session has been told.
#[derive(Debug, Clone)]
struct Memory {
    /// The rules have not been sent.
    first: bool,
    /// The page part last sent; "" for "no page"; None: never had one.
    told: Option<String>,
    /// Whether it may control the browser, as last told.
    control: Option<question::Control>,
    /// It was given the browser once, and so still has its tools.
    had_control: bool,
    nonce: String,
}

impl Memory {
    fn new() -> Self {
        Self {
            first: true,
            told: None,
            control: None,
            had_control: false,
            nonce: policy::nonce(),
        }
    }
}

/// Something to be allowed or denied.
#[derive(Debug)]
struct Ask {
    id: u64,
    title: String,
    arguments: String,
    /// What "allow for this conversation" would cover.
    remember: Option<String>,
    from: Asker,
}

#[derive(Debug)]
enum Asker {
    Goose(Permission),
    /// The browser itself, before it does what the agent wants.
    Browser(u64),
}

/// Whether goose's title of a tool call ("ferrite: open tab · https://…") is
/// that of one of the browser's own tools.
fn is_browser_tool(title: &str) -> bool {
    title
        .split(" · ")
        .next()
        .and_then(|t| t.strip_prefix(BROWSER)?.strip_prefix(": "))
        .is_some_and(|t| tools::is_tool(&t.replace(' ', "_")))
}

#[derive(Debug)]
pub struct Chat {
    pub status: Status,
    entries: Vec<Entry>,
    /// The first one is shown, the others wait for their turn.
    asks: VecDeque<Ask>,
    /// The id of the last one.
    last_ask: u64,
    /// Goes up with every question and every Stop.
    round: u64,
    /// A prompt asked before the session was open.
    waiting: Option<String>,
    /// The user's setting, kept up to date by the app.
    pub approval: AgentApproval,
    memory: Memory,
    /// As it was before the question being answered, in case that is never sent.
    before: Option<Memory>,
    /// toolCallId -> its place in `entries`.
    tools: HashMap<String, usize>,
    /// A session has been open, and then lost.
    opened: bool,
    forgotten: bool,
    /// Stop was asked for: nothing more may be allowed.
    stopping: bool,
    /// Characters of the answer so far.
    answered: usize,
    /// The lowest entry changed since the last update.
    changed: Option<usize>,
    /// The status or the permission changed.
    state_changed: bool,
}

impl Default for Chat {
    fn default() -> Self {
        Self::new()
    }
}

impl Chat {
    pub fn new() -> Self {
        Self {
            status: Status::Off,
            entries: Vec::new(),
            asks: VecDeque::new(),
            last_ask: 0,
            round: 0,
            waiting: None,
            approval: AgentApproval::Ask,
            memory: Memory::new(),
            before: None,
            tools: HashMap::new(),
            opened: false,
            forgotten: false,
            stopping: false,
            answered: 0,
            changed: None,
            state_changed: false,
        }
    }

    /// A question waits or is being answered.
    pub fn busy(&self) -> bool {
        self.waiting.is_some() || self.status == Status::Working
    }

    /// `page` None: nothing is shared. `browser`: the agent may control it.
    pub fn ask(
        &mut self,
        question: &str,
        page: Option<&Page>,
        redactor: &Redactor,
        locale: Option<&str>,
        ready_made: bool,
        browser: Option<Browser>,
    ) -> Option<Do> {
        if self.busy() || question.trim().is_empty() {
            return None;
        }
        if std::mem::take(&mut self.forgotten) {
            self.note(
                tr("Connected again, in a new conversation: the agent does not remember what is above.")
                    .into(),
            );
        }
        let shown = redactor.redact(question);
        let about = page.map(|p| question::about(p, redactor, &self.memory.nonce));
        let news = match (about, self.memory.told.as_deref()) {
            (Some(about), told) => (told != Some(about.as_str())).then_some(about),
            (None, Some(told)) if !told.is_empty() => Some(String::new()),
            (None, _) => None,
        };
        // It may have got the browser even if the question gets no further.
        self.memory.had_control |= browser.is_some();
        self.before = Some(self.memory.clone());
        let control = match (&browser, self.approval) {
            (None, _) => question::Control::Off,
            (Some(_), AgentApproval::Ask) => question::Control::Asks,
            (Some(_), _) => question::Control::Free,
        };
        let told = self.memory.control.replace(control);
        let control = (told != Some(control)).then_some(control);
        let prompt = question::prompt(
            &shown,
            news.as_deref(),
            control,
            self.memory.first,
            locale,
            ready_made,
        );
        self.memory.first = false;
        if news.is_some() {
            self.memory.told = news;
        }
        self.push(Entry::You {
            text: shown,
            page: page.map(|p| question::label(p, redactor)),
            sent: prompt.clone(),
        });
        self.answered = 0;
        self.stopping = false;
        self.round += 1;
        match self.status {
            Status::Ready => {
                self.set_status(Status::Working);
                Some(Do::Send(Command::Prompt {
                    text: prompt,
                    browser,
                }))
            }
            status => {
                self.waiting = Some(prompt);
                self.set_status(Status::Connecting);
                (status == Status::Off).then_some(Do::Connect)
            }
        }
    }

    /// Whether the agent is at work on a question, and has not been stopped.
    pub fn at_work(&self) -> bool {
        self.status == Status::Working && !self.stopping
    }

    /// Which question this is. What was asked for in one is not done in the next.
    pub fn round(&self) -> u64 {
        self.round
    }

    /// The browser asks before it does something for the agent. The answer
    /// comes as Command::Verdict with this ticket. False: no question is being
    /// answered, so nothing is to be done.
    pub fn ask_browser(
        &mut self,
        ticket: u64,
        title: &str,
        arguments: &str,
        remember: Option<&str>,
    ) -> bool {
        if !self.at_work() {
            return false;
        }
        self.enqueue(
            title,
            arguments,
            remember.map(policy::sanitize),
            Asker::Browser(ticket),
        );
        true
    }

    /// The browser does not wait for this answer any longer.
    pub fn withdraw(&mut self, ticket: u64) {
        let at = self
            .asks
            .iter()
            .position(|a| matches!(a.from, Asker::Browser(t) if t == ticket));
        if let Some(ask) = at.and_then(|i| self.asks.remove(i)) {
            self.state_changed = true;
            self.note(tf("Not answered: {title}", &[("title", &ask.title)]));
        }
    }

    fn enqueue(&mut self, title: &str, arguments: &str, remember: Option<String>, from: Asker) {
        self.last_ask += 1;
        self.asks.push_back(Ask {
            id: self.last_ask,
            title: policy::sanitize(title),
            arguments: policy::sanitize(arguments),
            remember,
            from,
        });
        self.state_changed = true;
    }

    /// Whether the agent has a session.
    pub fn is_open(&self) -> bool {
        self.opened
    }

    pub fn control_ended(&mut self) {
        self.note(
            tr("The conversation with the agent ended, so it no longer controls the browser.")
                .into(),
        );
    }

    pub fn problem(&mut self, text: String) {
        self.push(Entry::Problem { text });
    }

    /// Returns what is to be sent now.
    pub fn on_event(&mut self, event: Event) -> Vec<Command> {
        let mut send = Vec::new();
        // Off: what a dropped connection still says does not count.
        if self.status == Status::Off {
            return send;
        }
        let working = self.status == Status::Working;
        match event {
            Event::Open => {
                self.opened = true;
                match self.waiting.take() {
                    Some(prompt) => {
                        self.set_status(Status::Working);
                        // The connection was made with the browser, if it goes along.
                        send.push(Command::Prompt {
                            text: prompt,
                            browser: None,
                        });
                    }
                    None => self.set_status(Status::Ready),
                }
            }
            Event::Lost(reason) => {
                let asked = self.busy();
                self.waiting = None;
                send.extend(self.deny_all());
                self.memory = Memory::new();
                self.tools.clear();
                self.forgotten |= std::mem::take(&mut self.opened);
                self.set_status(Status::Off);
                if asked {
                    self.problem(reason);
                }
            }
            Event::Text(chunk) if working => self.text(&chunk),
            Event::Tool { id, title } if working => {
                self.tools.insert(id, self.entries.len());
                let title = policy::sanitize(&title);
                self.push(Entry::Tool {
                    title,
                    failed: false,
                });
            }
            Event::ToolFailed(id) => {
                if let Some(&i) = self.tools.get(&id) {
                    if let Some(Entry::Tool { failed, .. }) = self.entries.get_mut(i) {
                        *failed = true;
                        self.touch(i);
                    }
                }
            }
            Event::Permission(permission) => {
                // The browser decides about its own tools when they are used,
                // and asks the user itself. Only a session that was given the
                // browser is sure to mean those.
                let own = self.memory.had_control && is_browser_tool(&permission.title);
                if !self.at_work() || own {
                    let allow = own && self.at_work();
                    send.push(Command::Answer { permission, allow });
                } else if self.approval == AgentApproval::AllowAll && permission.can_allow() {
                    let title = policy::sanitize(&permission.title);
                    self.note(tf(
                        "Allowed by your settings: {title}",
                        &[("title", &title)],
                    ));
                    let allow = true;
                    send.push(Command::Answer { permission, allow });
                } else {
                    let (title, arguments) =
                        (permission.title.clone(), permission.arguments.clone());
                    self.enqueue(&title, &arguments, None, Asker::Goose(permission));
                }
            }
            Event::Unsent(why) if working => {
                self.memory = self.before.take().unwrap_or_else(Memory::new);
                return self.on_event(match why {
                    Some(why) => Event::Failed(why),
                    None => Event::Ended { stopped: true },
                });
            }
            Event::Ended { stopped } if working => {
                send.extend(self.deny_all());
                self.tools.clear();
                self.set_status(Status::Ready);
                if stopped {
                    self.note(tr("Stopped").into());
                }
            }
            Event::Failed(e) if working => {
                send.extend(self.deny_all());
                self.tools.clear();
                self.set_status(Status::Ready);
                self.problem(tf(
                    "No answer: {e}. If the network or the provider is down, the local model \
                     takes over with: sudo ai-local on",
                    &[("e", &e)],
                ));
            }
            _ => {}
        }
        send
    }

    /// Returns what is to be sent. If the status is Off afterwards, the caller
    /// drops its Link.
    pub fn stop(&mut self) -> Vec<Command> {
        self.round += 1;
        let mut send = Vec::new();
        if self.waiting.take().is_some() {
            // It was never sent, and the connection goes too.
            self.memory = Memory::new();
            self.forgotten |= std::mem::take(&mut self.opened);
            self.set_status(Status::Off);
            self.note(tr("Stopped").into());
        } else if self.status == Status::Working {
            send.extend(self.deny_all());
            send.push(Command::Cancel);
            self.stopping = true;
        }
        send
    }

    /// Answer the permission shown, if it still is the one with this id: a
    /// click meant for one that has been replaced must not allow the next.
    pub fn answer(&mut self, id: u64, verdict: Verdict) -> Option<Command> {
        match self.asks.front() {
            Some(ask) if ask.id == id => self.settle(verdict),
            _ => None,
        }
    }

    fn settle(&mut self, verdict: Verdict) -> Option<Command> {
        let Ask {
            title,
            remember,
            from,
            ..
        } = self.asks.pop_front()?;
        self.state_changed = true;
        let (verdict, command) = match from {
            Asker::Goose(permission) => {
                // There is no "always" for goose's tools.
                let allow = verdict == Verdict::Once && permission.can_allow();
                let verdict = if allow { Verdict::Once } else { Verdict::Deny };
                (verdict, Command::Answer { permission, allow })
            }
            Asker::Browser(ticket) => (verdict, Command::Verdict { ticket, verdict }),
        };
        self.note(match (verdict, remember) {
            (Verdict::Deny, _) => tf("Denied: {title}", &[("title", &title)]),
            (Verdict::Always, Some(what)) => tf(
                "Allowed: {title}. For this conversation: {what}",
                &[("title", &title), ("what", &what)],
            ),
            _ => tf("Allowed once: {title}", &[("title", &title)]),
        });
        Some(command)
    }

    fn deny_all(&mut self) -> Vec<Command> {
        std::iter::from_fn(|| self.settle(Verdict::Deny)).collect()
    }

    /// A new conversation. The caller drops its Link.
    pub fn clear(&mut self) {
        *self = Self {
            changed: Some(0),
            approval: self.approval,
            last_ask: self.last_ask,
            round: self.round + 1,
            ..Self::new()
        };
    }

    /// The whole prompt behind a question.
    pub fn sent(&self, entry: usize) -> Option<&str> {
        match self.entries.get(entry)? {
            Entry::You { sent, .. } => Some(sent),
            _ => None,
        }
    }

    /// What changed since the last time.
    pub fn take_update(&mut self) -> Option<Value> {
        let changed = self.changed.take();
        if !std::mem::take(&mut self.state_changed) && changed.is_none() {
            return None;
        }
        Some(self.update(changed.unwrap_or(self.entries.len())))
    }

    pub fn full_update(&self) -> Value {
        self.update(0)
    }

    fn update(&self, from: usize) -> Value {
        let permission = self.asks.front().map(|a| {
            json!({"id": a.id, "title": a.title, "arguments": a.arguments,
                   "browser": matches!(a.from, Asker::Browser(_)), "remember": a.remember})
        });
        json!({
            "from": from,
            "entries": self.entries.get(from..).unwrap_or_default(),
            "status": self.status,
            "permission": permission,
        })
    }

    fn set_status(&mut self, status: Status) {
        self.state_changed |= self.status != status;
        self.status = status;
    }

    fn touch(&mut self, entry: usize) {
        self.changed = Some(self.changed.map_or(entry, |c| c.min(entry)));
    }

    fn push(&mut self, entry: Entry) {
        self.touch(self.entries.len());
        self.entries.push(entry);
    }

    fn note(&mut self, text: String) {
        self.push(Entry::Note { text });
    }

    /// A piece of the answer.
    fn text(&mut self, chunk: &str) {
        let room = MAX_ANSWER.saturating_sub(self.answered);
        let chunk: String = chunk.chars().take(room).collect();
        if chunk.is_empty() {
            return;
        }
        self.answered += chunk.chars().count();
        let last = self.entries.len().saturating_sub(1);
        match self.entries.last_mut() {
            Some(Entry::Agent { text }) => {
                text.push_str(&chunk);
                self.touch(last);
            }
            _ => self.push(Entry::Agent { text: chunk }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::acp::Talk;

    fn r() -> Redactor {
        Redactor::new(&[], &[]).unwrap()
    }

    fn page(text: &str) -> Page {
        Page {
            url: "https://example.com/".into(),
            title: "Example".into(),
            selection: String::new(),
            text: text.into(),
        }
    }

    fn ask(c: &mut Chat, question: &str, page: Option<&Page>) -> Option<Do> {
        c.ask(question, page, &r(), None, false, None)
    }

    /// The prompt that goes out for a question in an open session.
    fn sent(c: &mut Chat, page: Option<&Page>) -> String {
        let Some(Do::Send(Command::Prompt { text: p, .. })) = ask(c, "q", page) else {
            panic!("not sent");
        };
        c.on_event(Event::Ended { stopped: false });
        p
    }

    fn open() -> Chat {
        let mut c = Chat::new();
        assert!(matches!(ask(&mut c, "hi", None), Some(Do::Connect)));
        assert_eq!(c.on_event(Event::Open).len(), 1);
        c.on_event(Event::Ended { stopped: false });
        c
    }

    fn working() -> Chat {
        let mut c = open();
        assert!(ask(&mut c, "do it", None).is_some());
        c
    }

    fn permission(title: &str) -> Event {
        let (mut talk, _) = Talk::start(None);
        talk.receive(&json!({"id": 1, "result": {}})).unwrap();
        talk.receive(&json!({"id": 2, "result": {"sessionId": "s"}}))
            .unwrap();
        let mut step = talk
            .receive(&json!({"id": title, "method": "session/request_permission",
                "params": {"sessionId": "s", "toolCall": {"title": title},
                           "options": [{"optionId": "y", "kind": "allow_once"}]}}))
            .unwrap();
        step.events.remove(0)
    }

    fn refused(send: &[Command], title: &str) -> bool {
        matches!(send.first(), Some(Command::Answer { permission, allow: false })
            if permission.title == title)
    }

    fn shown(c: &Chat) -> u64 {
        c.full_update()["permission"]["id"].as_u64().unwrap()
    }

    fn json_of(c: &Chat) -> String {
        c.full_update().to_string()
    }

    #[test]
    fn a_question_waits_for_the_session_and_is_redacted() {
        let mut c = Chat::new();
        assert!(ask(&mut c, "  ", None).is_none());
        assert!(matches!(
            ask(&mut c, "why? password=hunter2", None),
            Some(Do::Connect)
        ));
        assert!(c.busy() && c.status == Status::Connecting);
        assert!(ask(&mut c, "another", None).is_none());
        assert!(c.sent(0).unwrap().contains("password=[REDACTED]"));
        assert!(!json_of(&c).contains("hunter2"));
        let send = c.on_event(Event::Open);
        assert!(
            matches!(&send[..], [Command::Prompt { text, .. }] if Some(text.as_str()) == c.sent(0))
        );
        c.on_event(Event::Text("Be".into()));
        c.on_event(Event::Text("cause".into()));
        assert!(c.on_event(Event::Ended { stopped: false }).is_empty());
        assert!(matches!(&c.entries[1], Entry::Agent { text } if text == "Because"));
        assert_eq!(c.status, Status::Ready);
        assert!(c.sent(1).is_none());
    }

    #[test]
    fn the_page_is_only_sent_when_changed() {
        let mut c = open();
        assert!(c.sent(0).unwrap().contains("You help the user"));
        let a = page("alpha");
        let p = sent(&mut c, Some(&a));
        assert!(p.contains("alpha") && !p.contains("You help the user"));
        let p = sent(&mut c, Some(&a));
        assert_eq!(p, "The question: q");
        // Still shown as sent along.
        let last = c.entries.last().unwrap();
        assert!(matches!(last, Entry::You { page: Some(t), .. } if t == "Example"));
        assert!(sent(&mut c, Some(&page("beta"))).contains("beta"));
        assert!(sent(&mut c, None).contains("does not share any page"));
        assert_eq!(sent(&mut c, None), "The question: q");
        assert!(sent(&mut c, Some(&a)).contains("alpha"));
    }

    #[test]
    fn a_lost_connection() {
        let mut c = working();
        c.on_event(permission("t"));
        c.on_event(Event::Lost("gone".into()));
        assert!(c.status == Status::Off && !c.busy() && c.asks.is_empty());
        assert!(matches!(c.entries.last(), Some(Entry::Problem { text }) if text == "gone"));
        assert!(matches!(ask(&mut c, "again", None), Some(Do::Connect)));
        let n = c.entries.len();
        assert!(matches!(&c.entries[n - 2], Entry::Note { text } if text.starts_with("Connected")));
        // The rules again, in the new conversation.
        assert!(c.sent(n - 1).unwrap().contains("You help the user"));
        // Lost while connecting: the waiting question is not sent later.
        c.on_event(Event::Lost("nope".into()));
        assert!(c.on_event(Event::Open).is_empty());
        assert_eq!(c.status, Status::Off);
        // Lost while idle is no news.
        let mut c = open();
        let n = c.entries.len();
        c.on_event(Event::Lost("gone".into()));
        assert_eq!(c.entries.len(), n);
    }

    #[test]
    fn permissions_are_answered_or_refused() {
        let mut c = working();
        assert!(c.on_event(permission("one\u{202e}")).is_empty());
        assert_eq!(c.full_update()["permission"]["title"], "one");
        assert!(c.full_update()["permission"]["remember"].is_null());
        // The next one waits for its turn, and a second click on the first
        // does not reach it.
        assert!(c.on_event(permission("two")).is_empty());
        assert_eq!(shown(&c), 1);
        assert!(refused(
            &[c.answer(1, Verdict::Deny).unwrap()],
            "one\u{202e}"
        ));
        assert!(c.answer(1, Verdict::Once).is_none());
        assert_eq!(c.full_update()["permission"]["title"], "two");
        assert!(matches!(
            c.answer(shown(&c), Verdict::Once),
            Some(Command::Answer { allow: true, .. })
        ));
        assert!(c.answer(2, Verdict::Once).is_none());
        assert!(json_of(&c).contains("Allowed once: two"));
        // goose's tools are never allowed for longer.
        c.on_event(permission("always"));
        let send = c.answer(shown(&c), Verdict::Always).unwrap();
        assert!(refused(&[send], "always"));
        c.on_event(permission("three"));
        c.on_event(permission("four"));
        let send = c.stop();
        assert!(refused(&send, "three") && refused(&send[1..], "four"));
        assert!(matches!(send[2], Command::Cancel));
        assert!(json_of(&c).contains("Denied: three"));
        assert!(refused(&c.on_event(permission("late")), "late"));
        c.on_event(Event::Ended { stopped: true });
        assert!(matches!(c.entries.last(), Some(Entry::Note { text }) if text == "Stopped"));
        assert!(refused(&c.on_event(permission("idle")), "idle"));
        assert!(c.full_update()["permission"].is_null());
        // Ids are not used again in a new conversation.
        let last = c.last_ask;
        c.clear();
        ask(&mut c, "x", None);
        c.on_event(Event::Open);
        c.on_event(permission("c"));
        assert_eq!(shown(&c), last + 1);
    }

    #[test]
    fn the_setting_to_allow_without_asking() {
        let mut c = working();
        c.approval = AgentApproval::AllowBrowser;
        assert!(c.on_event(permission("restart")).is_empty());
        let id = shown(&c);
        c.answer(id, Verdict::Deny);
        c.approval = AgentApproval::AllowAll;
        let send = c.on_event(permission("restart"));
        assert!(matches!(&send[..], [Command::Answer { allow: true, .. }]));
        assert!(json_of(&c).contains("Allowed by your settings: restart"));
        assert!(c.full_update()["permission"].is_null());
        // Not after Stop.
        c.stop();
        assert!(refused(&c.on_event(permission("late")), "late"));
        c.on_event(Event::Ended { stopped: true });
        // The agent is told, and told again when it changes.
        assert!(control(&mut c, true).contains("not to be asked"));
        c.on_event(Event::Ended { stopped: false });
        c.approval = AgentApproval::Ask;
        assert!(control(&mut c, true).contains("The user approves"));
        c.approval = AgentApproval::AllowAll;
        c.clear();
        assert_eq!(c.approval, AgentApproval::AllowAll);
    }

    fn control(c: &mut Chat, on: bool) -> String {
        let browser = on.then(|| Browser {
            url: "http://127.0.0.1:1/mcp".into(),
            token: "t".into(),
        });
        let Some(Do::Send(Command::Prompt { text, browser: b })) =
            c.ask("q", None, &r(), None, false, browser)
        else {
            panic!("not sent");
        };
        assert_eq!(b.is_some(), on);
        text
    }

    #[test]
    fn the_browser_asks_for_itself() {
        let mut c = open();
        // Without the browser such a title is somebody else's.
        ask(&mut c, "q", None);
        assert!(c.on_event(permission("ferrite: click")).is_empty());
        assert!(!c.asks.is_empty());
        c.on_event(Event::Ended { stopped: false });
        assert!(!c.ask_browser(1, "Click", "", Some("clicks")));

        assert!(control(&mut c, true).contains("lets you control the browser"));
        for own in ["ferrite: click", "ferrite: open tab · https://a.example/"] {
            let send = c.on_event(permission(own));
            assert!(
                matches!(&send[..], [Command::Answer { allow: true, .. }]),
                "{own}"
            );
        }
        for other in [
            "actions: click",
            "ferrite: reboot",
            "ferrite x: click",
            "changes: write · ferrite: click",
        ] {
            assert!(c.on_event(permission(other)).is_empty(), "{other}");
            c.answer(shown(&c), Verdict::Deny);
        }
        assert!(c.ask_browser(
            7,
            "Click \u{201c}Buy\u{202e}\u{201d}",
            "on a.example",
            Some("clicks")
        ));
        assert_eq!(
            c.full_update()["permission"]["title"],
            "Click \u{201c}Buy\u{201d}"
        );
        assert_eq!(c.full_update()["permission"]["remember"], "clicks");
        assert!(matches!(
            c.answer(shown(&c), Verdict::Always),
            Some(Command::Verdict {
                ticket: 7,
                verdict: Verdict::Always
            })
        ));
        assert!(json_of(&c).contains("For this conversation: clicks"));
        // The browser gives up waiting.
        assert!(c.ask_browser(8, "Type", "", Some("x")));
        c.withdraw(8);
        assert!(c.asks.is_empty() && json_of(&c).contains("Not answered: Type"));
        // Stop answers for the user.
        assert!(c.ask_browser(9, "Type", "", Some("x")));
        let (deny, round) = (Verdict::Deny, c.round());
        assert!(
            matches!(&c.stop()[..], [Command::Verdict { ticket: 9, verdict }, Command::Cancel]
                if *verdict == deny)
        );
        assert_ne!(c.round(), round);
        assert!(!c.at_work() && !c.ask_browser(10, "Type", "", Some("x")));
        let send = c.on_event(permission("ferrite: click"));
        assert!(refused(&send, "ferrite: click"));
        c.on_event(Event::Ended { stopped: true });

        // It is told when that changes, and only then.
        assert!(!control(&mut c, true).contains("control the browser"));
        c.on_event(Event::Ended { stopped: false });
        assert!(control(&mut c, false).contains("You cannot click"));
        // The tools are still there: the browser is the one that refuses.
        assert_eq!(c.on_event(permission("ferrite: click")).len(), 1);
        // A lost connection answers too.
        assert!(c.ask_browser(11, "Type", "", Some("x")));
        let send = c.on_event(Event::Lost("gone".into()));
        assert!(matches!(&send[..], [Command::Verdict { ticket: 11, .. }]));
    }

    #[test]
    fn what_was_never_sent_is_sent_with_the_next_question() {
        for why in [None, Some("no".to_string())] {
            let mut c = open();
            ask(&mut c, "a", Some(&page("alpha")));
            c.on_event(Event::Unsent(why));
            assert_eq!(c.status, Status::Ready);
            assert!(sent(&mut c, Some(&page("alpha"))).contains("alpha"));
            // The browser's rules too.
            control(&mut c, true);
            c.on_event(Event::Unsent(None));
            assert!(control(&mut c, true).contains("lets you control the browser"));
        }
    }

    #[test]
    fn stopping_a_waiting_question() {
        let mut c = Chat::new();
        ask(&mut c, "hi", Some(&page("alpha")));
        assert!(c.stop().is_empty());
        assert!(c.status == Status::Off && !c.busy());
        assert!(c.on_event(Event::Open).is_empty());
        // Nothing was sent, so all of it goes with the next one.
        assert!(matches!(
            ask(&mut c, "hi", Some(&page("alpha"))),
            Some(Do::Connect)
        ));
        let p = c.sent(c.entries.len() - 1).unwrap();
        assert!(p.contains("You help the user") && p.contains("alpha"));
    }

    #[test]
    fn failures_tools_and_long_answers() {
        let mut c = working();
        c.on_event(Event::Tool {
            id: "t".into(),
            title: "unit status".into(),
        });
        c.take_update();
        c.on_event(Event::ToolFailed("t".into()));
        let u = c.take_update().unwrap();
        assert_eq!(
            u["entries"][0],
            json!({"kind": "tool", "title": "unit status", "failed": true})
        );
        c.on_event(Event::Text("a".repeat(MAX_ANSWER - 1)));
        c.on_event(Event::Text("bbb".into()));
        assert!(
            matches!(c.entries.last(), Some(Entry::Agent { text }) if text.len() == MAX_ANSWER)
        );
        c.on_event(Event::Failed("no net".into()));
        assert_eq!(c.status, Status::Ready);
        assert!(json_of(&c).contains("No answer: no net. If the network"));
    }

    #[test]
    fn updates_are_incremental() {
        let mut c = Chat::new();
        assert!(c.take_update().is_none());
        ask(&mut c, "hi", None);
        let u = c.take_update().unwrap();
        assert_eq!(u["from"], 0);
        assert_eq!(u["status"], "connecting");
        assert_eq!(
            u["entries"][0],
            json!({"kind": "you", "text": "hi", "page": null})
        );
        assert!(c.take_update().is_none());
        c.on_event(Event::Open);
        let u = c.take_update().unwrap();
        assert_eq!((&u["from"], &u["entries"]), (&json!(1), &json!([])));
        c.on_event(Event::Text("a".into()));
        c.take_update();
        c.on_event(Event::Text("b".into()));
        let u = c.take_update().unwrap();
        assert_eq!(u["from"], 1);
        assert_eq!(u["entries"], json!([{"kind": "agent", "text": "ab"}]));
        c.clear();
        let u = c.take_update().unwrap();
        assert_eq!(
            u,
            json!({"from": 0, "entries": [], "status": "off", "permission": null})
        );
        assert!(c.take_update().is_none());
    }
}
