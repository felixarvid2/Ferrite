//! The conversation as it is shown, and what is to be done with it. No IO: the
//! caller owns the Link and passes its events here.

use std::collections::HashMap;

use ferrite_mcp::policy;
use serde::Serialize;
use serde_json::{json, Value};

use super::acp::{Command, Event, Permission};
use super::question::{self, Page};
use super::redact::Redactor;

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
#[derive(Debug)]
struct Memory {
    /// The rules have not been sent.
    first: bool,
    /// The page part last sent; "" for "no page"; None: never had one.
    told: Option<String>,
    nonce: String,
}

impl Memory {
    fn new() -> Self {
        Self {
            first: true,
            told: None,
            nonce: policy::nonce(),
        }
    }
}

#[derive(Debug)]
pub struct Chat {
    pub status: Status,
    entries: Vec<Entry>,
    /// The one shown, with its id.
    permission: Option<(u64, Permission)>,
    /// The id of the last one shown.
    permissions: u64,
    /// A prompt asked before the session was open.
    waiting: Option<String>,
    memory: Memory,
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
            permission: None,
            permissions: 0,
            waiting: None,
            memory: Memory::new(),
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

    /// `page` None: nothing is shared.
    pub fn ask(
        &mut self,
        question: &str,
        page: Option<&Page>,
        redactor: &Redactor,
        locale: Option<&str>,
        ready_made: bool,
    ) -> Option<Do> {
        if self.busy() || question.trim().is_empty() {
            return None;
        }
        if std::mem::take(&mut self.forgotten) {
            self.note(
                "Connected again, in a new conversation: the agent does not remember what is above."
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
        let prompt = question::prompt(
            &shown,
            news.as_deref(),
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
        match self.status {
            Status::Ready => {
                self.set_status(Status::Working);
                Some(Do::Send(Command::Prompt(prompt)))
            }
            status => {
                self.waiting = Some(prompt);
                self.set_status(Status::Connecting);
                (status == Status::Off).then_some(Do::Connect)
            }
        }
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
                        send.push(Command::Prompt(prompt));
                    }
                    None => self.set_status(Status::Ready),
                }
            }
            Event::Lost(reason) => {
                let asked = self.busy();
                self.waiting = None;
                self.permission = None;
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
            Event::Permission(mut permission) => {
                permission.title = policy::sanitize(&permission.title);
                permission.arguments = policy::sanitize(&permission.arguments);
                if !working || self.stopping {
                    send.push(Command::Answer {
                        permission,
                        allow: false,
                    });
                } else {
                    // Only one can be seen, so an older one is refused.
                    send.extend(self.settle(false));
                    self.permissions += 1;
                    self.permission = Some((self.permissions, permission));
                    self.state_changed = true;
                }
            }
            Event::Ended { stopped } if working => {
                send.extend(self.settle(false));
                self.tools.clear();
                self.set_status(Status::Ready);
                if stopped {
                    self.note("Stopped".into());
                }
            }
            Event::Failed(e) if working => {
                send.extend(self.settle(false));
                self.tools.clear();
                self.set_status(Status::Ready);
                self.problem(format!(
                    "No answer: {e}. If the network or the provider is down, the local model \
                     takes over with: sudo ai-local on"
                ));
            }
            _ => {}
        }
        send
    }

    /// Returns what is to be sent. If the status is Off afterwards, the caller
    /// drops its Link.
    pub fn stop(&mut self) -> Vec<Command> {
        let mut send = Vec::new();
        if self.waiting.take().is_some() {
            // It was never sent, and the connection goes too.
            self.memory = Memory::new();
            self.forgotten |= std::mem::take(&mut self.opened);
            self.set_status(Status::Off);
            self.note("Stopped".into());
        } else if self.status == Status::Working {
            send.extend(self.settle(false));
            send.push(Command::Cancel);
            self.stopping = true;
        }
        send
    }

    /// Answer the permission shown, if it still is the one with this id: a
    /// click meant for one that has been replaced must not allow the next.
    pub fn answer(&mut self, id: u64, allow: bool) -> Option<Command> {
        match &self.permission {
            Some((shown, _)) if *shown == id => self.settle(allow),
            _ => None,
        }
    }

    fn settle(&mut self, allow: bool) -> Option<Command> {
        let (_, permission) = self.permission.take()?;
        self.state_changed = true;
        let verdict = if allow && permission.can_allow() {
            "Allowed once"
        } else {
            "Denied"
        };
        self.note(format!("{verdict}: {}", permission.title));
        Some(Command::Answer { permission, allow })
    }

    /// A new conversation. The caller drops its Link.
    pub fn clear(&mut self) {
        *self = Self {
            changed: Some(0),
            permissions: self.permissions,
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
        let permission = self
            .permission
            .as_ref()
            .map(|(id, p)| json!({"id": id, "title": p.title, "arguments": p.arguments}));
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
        c.ask(question, page, &r(), None, false)
    }

    /// The prompt that goes out for a question in an open session.
    fn sent(c: &mut Chat, page: Option<&Page>) -> String {
        let Some(Do::Send(Command::Prompt(p))) = ask(c, "q", page) else {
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
        let (mut talk, _) = Talk::start();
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
        assert!(matches!(&send[..], [Command::Prompt(p)] if Some(p.as_str()) == c.sent(0)));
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
        assert!(c.status == Status::Off && !c.busy() && c.permission.is_none());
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
        assert!(refused(&c.on_event(permission("two")), "one"));
        assert!(matches!(
            c.answer(shown(&c), true),
            Some(Command::Answer { allow: true, .. })
        ));
        assert!(c.answer(2, true).is_none());
        assert!(json_of(&c).contains("Allowed once: two"));
        c.on_event(permission("three"));
        let send = c.stop();
        assert!(refused(&send, "three") && matches!(send[1], Command::Cancel));
        assert!(json_of(&c).contains("Denied: three"));
        assert!(refused(&c.on_event(permission("late")), "late"));
        c.on_event(Event::Ended { stopped: true });
        assert!(matches!(c.entries.last(), Some(Entry::Note { text }) if text == "Stopped"));
        assert!(refused(&c.on_event(permission("idle")), "idle"));
        assert!(c.full_update()["permission"].is_null());
    }

    #[test]
    fn a_click_on_a_replaced_permission_does_nothing() {
        let mut c = working();
        c.on_event(permission("a"));
        let a = shown(&c);
        assert_eq!(a, 1);
        c.on_event(permission("b"));
        c.take_update();
        assert!(c.answer(a, true).is_none());
        assert!(c.take_update().is_none());
        assert_eq!(c.full_update()["permission"]["title"], "b");
        assert_eq!(shown(&c), 2);
        // Ids are not used again in a new conversation.
        c.clear();
        ask(&mut c, "x", None);
        c.on_event(Event::Open);
        c.on_event(permission("c"));
        assert_eq!(shown(&c), 3);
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
