//! ACP (Agent Client Protocol) as spoken with `goose serve`: JSON-RPC 2.0.
//! The protocol only, no IO; ported from felixarvid2/terminal.
//!
//!   ferrite -> goose  initialize, session/new, session/load, session/prompt
//!                     (requests), session/cancel (notification)
//!   goose -> ferrite  session/update (notification),
//!                     session/request_permission (request)

use std::collections::HashMap;

use serde_json::{json, Value};

use crate::i18n::tr;

const PROTOCOL_VERSION: u64 = 1;
/// goose's working directory for sessions: the agent's own home.
const AGENT_CWD: &str = "/var/lib/ai";
const MAX_ARGS_SHOWN: usize = 600;
fn no_browser() -> String {
    tr(
        "this version of goose cannot be given the browser. Turn off \
        “Let the agent control the browser” and ask again",
    )
    .into()
}

/// From the connection to the browser.
#[derive(Debug, Clone)]
pub enum Event {
    /// The session is open.
    Open,
    /// The connection is over.
    Lost(String),
    Text(String),
    Tool {
        id: String,
        title: String,
    },
    ToolFailed(String),
    Permission(Permission),
    /// The answer to a prompt is complete.
    Ended {
        stopped: bool,
    },
    /// The prompt was not answered.
    Failed(String),
    /// The question never reached the agent: it failed, or was stopped (None).
    Unsent(Option<String>),
}

/// goose asks before using a tool. There is deliberately no "always allow":
/// text on a web page can carry instructions to the agent.
#[derive(Debug, Clone)]
pub struct Permission {
    /// JSON-RPC id of goose's request, echoed in the answer.
    pub request: Value,
    pub title: String,
    pub arguments: String,
    once: Option<String>,
    deny: Option<String>,
}

impl Permission {
    /// Can it be allowed just this once? Otherwise allowing cancels it.
    pub fn can_allow(&self) -> bool {
        self.once.is_some()
    }
}

/// The browser as an MCP server for the agent (streamable HTTP on this
/// computer).
#[derive(Clone, PartialEq)]
pub struct Browser {
    pub url: String,
    pub token: String,
}

impl std::fmt::Debug for Browser {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Browser({})", self.url)
    }
}

/// Name of that server in goose, and so of the browser's tools.
pub const BROWSER: &str = "ferrite";

/// The user's answer to a permission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Deny,
    Once,
    /// For the rest of the conversation: only for what the browser itself
    /// asks, never for goose's own tools.
    Always,
}

/// From the browser to the connection.
#[derive(Debug, Clone)]
pub enum Command {
    /// With the browser as a server, the session gets it first if it does
    /// not have it yet.
    Prompt {
        text: String,
        browser: Option<Browser>,
    },
    Cancel,
    Answer {
        permission: Permission,
        allow: bool,
    },
    /// The answer to what the browser asked: for the caller, not for goose.
    Verdict {
        ticket: u64,
        verdict: Verdict,
    },
}

/// What one step leads to.
#[derive(Debug, Default)]
pub struct Step {
    pub send: Vec<Value>,
    pub events: Vec<Event>,
}

#[derive(Debug, Clone, Copy)]
enum Pending {
    Initialize,
    NewSession,
    LoadSession,
    Prompt,
}

#[derive(Debug)]
struct Loading {
    /// None: cancelled meanwhile.
    prompt: Option<String>,
    browser: Browser,
}

fn servers(browser: Option<&Browser>) -> Value {
    browser.map_or(json!([]), |b| {
        json!([{"type": "http", "name": BROWSER, "url": b.url, "headers": [
            {"name": "Authorization", "value": format!("Bearer {}", b.token)}]}])
    })
}

/// The state of one connection, which has one session.
#[derive(Debug, Default)]
pub struct Talk {
    next_id: u64,
    pending: HashMap<u64, Pending>,
    session: Option<String>,
    prompting: bool,
    /// goose can take the browser as a server, and give it to a session that
    /// exists already.
    takes_servers: bool,
    can_load: bool,
    /// The one the session has.
    browser: Option<Browser>,
    /// The prompt that waits while the session is loaded again with the
    /// browser added. What goose replays meanwhile is old news.
    loading: Option<Loading>,
    /// toolCallId -> title.
    tools: HashMap<String, String>,
}

impl Talk {
    /// The state, and the first message to send.
    pub fn start(browser: Option<Browser>) -> (Self, Value) {
        let mut talk = Self {
            browser,
            ..Self::default()
        };
        let init = talk.request(
            Pending::Initialize,
            "initialize",
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                // No file system or terminal access for the agent through us.
                "clientCapabilities": {"fs": {"readTextFile": false, "writeTextFile": false},
                                       "terminal": false},
                "clientInfo": {"name": "ferrite", "version": env!("CARGO_PKG_VERSION")},
            }),
        );
        (talk, init)
    }

    fn request(&mut self, kind: Pending, method: &str, params: Value) -> Value {
        self.next_id += 1;
        self.pending.insert(self.next_id, kind);
        json!({"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params})
    }

    pub fn command(&mut self, command: Command) -> Step {
        let mut step = Step::default();
        match command {
            Command::Prompt { text, browser } => match (self.session.clone(), self.prompting) {
                (None, _) => step.events.push(Event::Unsent(Some(
                    tr("the session is not open yet").into(),
                ))),
                (Some(_), true) => step
                    .events
                    .push(Event::Failed(tr("the agent is still answering").into())),
                (Some(sid), false) => match browser {
                    Some(b) if self.browser.as_ref() != Some(&b) => {
                        if !(self.takes_servers && self.can_load) {
                            step.events.push(Event::Unsent(Some(no_browser())));
                            return step;
                        }
                        let params = json!({"sessionId": sid, "cwd": AGENT_CWD,
                                            "mcpServers": servers(Some(&b))});
                        step.send
                            .push(self.request(Pending::LoadSession, "session/load", params));
                        self.loading = Some(Loading {
                            prompt: Some(text),
                            browser: b,
                        });
                        self.prompting = true;
                    }
                    _ => step.send.push(self.prompt(&sid, &text)),
                },
            },
            Command::Verdict { .. } => {}
            Command::Cancel => {
                if let Some(loading) = &mut self.loading {
                    // The prompt was not sent. It ends when the session is loaded.
                    loading.prompt = None;
                } else if let Some(sid) = self.session.as_ref().filter(|_| self.prompting) {
                    step.send
                        .push(json!({"jsonrpc": "2.0", "method": "session/cancel",
                                          "params": {"sessionId": sid}}));
                }
            }
            Command::Answer { permission, allow } => {
                let option = if allow {
                    permission.once
                } else {
                    permission.deny
                };
                step.send.push(answer(permission.request, option));
            }
        }
        step
    }

    fn prompt(&mut self, session: &str, text: &str) -> Value {
        self.prompting = true;
        let params = json!({"sessionId": session, "prompt": [{"type": "text", "text": text}]});
        self.request(Pending::Prompt, "session/prompt", params)
    }

    /// A message from goose. Err: the connection is of no use.
    pub fn receive(&mut self, message: &Value) -> Result<Step, String> {
        let mut step = Step::default();
        match classify(message) {
            Incoming::Response { id, result } => match (self.pending.remove(&id), result) {
                (Some(Pending::Initialize), Ok(result)) => {
                    let can = |path: &str| {
                        result
                            .pointer(&format!("/agentCapabilities/{path}"))
                            .and_then(Value::as_bool)
                            == Some(true)
                    };
                    self.takes_servers = can("mcpCapabilities/http");
                    self.can_load = can("loadSession");
                    if self.browser.is_some() && !self.takes_servers {
                        return Err(no_browser());
                    }
                    // These come on top of the extensions of goose's config.yaml.
                    let params =
                        json!({"cwd": AGENT_CWD, "mcpServers": servers(self.browser.as_ref())});
                    step.send
                        .push(self.request(Pending::NewSession, "session/new", params));
                }
                (Some(Pending::NewSession), Ok(result)) => {
                    let sid = result
                        .get("sessionId")
                        .and_then(Value::as_str)
                        .ok_or_else(|| tr("goose sent no session id"))?;
                    self.session = Some(sid.to_string());
                    step.events.push(Event::Open);
                }
                (Some(Pending::LoadSession), result) => {
                    self.prompting = false;
                    let Some(loading) = self.loading.take() else {
                        return Ok(step);
                    };
                    match (result, loading.prompt, self.session.clone()) {
                        (Err(e), _, _) => step.events.push(Event::Unsent(Some(e))),
                        (Ok(_), Some(text), Some(sid)) => {
                            self.browser = Some(loading.browser);
                            step.send.push(self.prompt(&sid, &text));
                        }
                        (Ok(_), _, _) => {
                            self.browser = Some(loading.browser);
                            step.events.push(Event::Unsent(None));
                        }
                    }
                }
                (Some(Pending::Prompt), result) => {
                    self.prompting = false;
                    step.events.push(match result {
                        Ok(result) => Event::Ended {
                            stopped: result.get("stopReason").and_then(Value::as_str)
                                == Some("cancelled"),
                        },
                        Err(e) => Event::Failed(e),
                    });
                }
                (Some(Pending::Initialize | Pending::NewSession), Err(e)) => {
                    return Err(format!("goose: {e}"));
                }
                (None, _) => {}
            },
            Incoming::Request { id, method, params } => {
                if method != "session/request_permission" {
                    // fs/*, terminal/*: we announce no such capabilities.
                    step.send.push(json!({"jsonrpc": "2.0", "id": id, "error": {
                        "code": -32601, "message": format!("method not supported: {method}")}}));
                } else if self.loading.is_none()
                    && self.session.is_some()
                    && params.get("sessionId").and_then(Value::as_str) == self.session.as_deref()
                {
                    step.events
                        .push(Event::Permission(permission(id, &params, &self.tools)));
                } else {
                    step.send.push(answer(id, None));
                }
            }
            Incoming::Update { session, update } => {
                if self.loading.is_none() && (session.is_none() || session == self.session) {
                    step.events.extend(update_event(&update, &mut self.tools));
                }
            }
            Incoming::Other => {}
        }
        Ok(step)
    }
}

#[derive(Debug, PartialEq)]
enum Incoming {
    Response {
        id: u64,
        result: Result<Value, String>,
    },
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    Update {
        session: Option<String>,
        update: Value,
    },
    Other,
}

fn string(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_string)
}

fn classify(msg: &Value) -> Incoming {
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    match (msg.get("method").and_then(Value::as_str), msg.get("id")) {
        (None, Some(id)) => {
            let Some(id) = id.as_u64() else {
                return Incoming::Other;
            };
            let result = match msg.get("error") {
                Some(e) => {
                    let mut text = string(e, "message").unwrap_or_else(|| "error".into());
                    if let Some(data) = e.get("data").filter(|d| !d.is_null()) {
                        let data = data
                            .as_str()
                            .map(str::to_string)
                            .unwrap_or_else(|| data.to_string());
                        text = format!("{text}: {data}");
                    }
                    Err(text)
                }
                None => Ok(msg.get("result").cloned().unwrap_or(Value::Null)),
            };
            Incoming::Response { id, result }
        }
        (Some(method), Some(id)) => Incoming::Request {
            id: id.clone(),
            method: method.to_string(),
            params,
        },
        (Some("session/update"), None) => Incoming::Update {
            session: string(&params, "sessionId"),
            update: params.get("update").cloned().unwrap_or(Value::Null),
        },
        _ => Incoming::Other,
    }
}

fn update_event(update: &Value, tools: &mut HashMap<String, String>) -> Option<Event> {
    match update.get("sessionUpdate").and_then(Value::as_str)? {
        "agent_message_chunk" => {
            let content = update.get("content")?;
            (string(content, "type")? == "text")
                .then(|| Event::Text(string(content, "text").unwrap_or_default()))
        }
        "tool_call" => {
            let id = string(update, "toolCallId").unwrap_or_default();
            let title = string(update, "title").unwrap_or_else(|| "tool".into());
            tools.insert(id.clone(), title.clone());
            Some(Event::Tool { id, title })
        }
        "tool_call_update" if string(update, "status").as_deref() == Some("failed") => Some(
            Event::ToolFailed(string(update, "toolCallId").unwrap_or_default()),
        ),
        _ => None,
    }
}

fn permission(request: Value, params: &Value, tools: &HashMap<String, String>) -> Permission {
    let call = params.get("toolCall").cloned().unwrap_or(Value::Null);
    let title = string(&call, "title")
        .or_else(|| {
            string(&call, "toolCallId")
                .as_ref()
                .and_then(|id| tools.get(id))
                .cloned()
        })
        .unwrap_or_else(|| "tool".into());
    let arguments = match call.get("rawInput") {
        None | Some(Value::Null) => String::new(),
        Some(Value::Object(m)) if m.is_empty() => String::new(),
        Some(Value::String(s)) => short(s),
        Some(v) => short(&v.to_string()),
    };
    let options = params.get("options").and_then(Value::as_array);
    let option = |kind: &str| {
        options
            .into_iter()
            .flatten()
            .find(|o| o.get("kind").and_then(Value::as_str) == Some(kind))
            .and_then(|o| string(o, "optionId"))
    };
    Permission {
        request,
        title,
        arguments,
        once: option("allow_once"),
        deny: option("reject_once"),
    }
}

fn short(text: &str) -> String {
    match text.char_indices().nth(MAX_ARGS_SHOWN) {
        Some((i, _)) => format!("{} …", text.get(..i).unwrap_or_default()),
        None => text.to_string(),
    }
}

/// Without an option the request is cancelled, which goose treats as a refusal.
fn answer(request: Value, option: Option<String>) -> Value {
    let outcome = match option {
        Some(id) => json!({"outcome": "selected", "optionId": id}),
        None => json!({"outcome": "cancelled"}),
    };
    json!({"jsonrpc": "2.0", "id": request, "result": {"outcome": outcome}})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open() -> Talk {
        let (mut talk, init) = Talk::start(None);
        assert_eq!(init["method"], "initialize");
        assert_eq!(init["params"]["clientInfo"]["name"], "ferrite");
        assert_eq!(init["params"]["clientCapabilities"]["terminal"], false);
        let step = talk.receive(&json!({"id": 1, "result": {}})).unwrap();
        assert_eq!(step.send[0]["method"], "session/new");
        assert_eq!(
            step.send[0]["params"],
            json!({"cwd": "/var/lib/ai", "mcpServers": []})
        );
        let step = talk
            .receive(&json!({"id": 2, "result": {"sessionId": "s"}}))
            .unwrap();
        assert!(matches!(step.events[..], [Event::Open]));
        talk
    }

    fn prompt(text: &str) -> Command {
        Command::Prompt {
            text: text.into(),
            browser: None,
        }
    }

    fn browser() -> Browser {
        Browser {
            url: "http://127.0.0.1:4000/mcp".into(),
            token: "t0ken".into(),
        }
    }

    fn with_browser(text: &str) -> Command {
        Command::Prompt {
            text: text.into(),
            browser: Some(browser()),
        }
    }

    fn capable() -> Value {
        json!({"id": 1, "result": {"agentCapabilities":
            {"loadSession": true, "mcpCapabilities": {"http": true}}}})
    }

    /// An open session of a goose that can take the browser.
    fn open_capable(b: Option<Browser>) -> Talk {
        let (mut talk, _) = Talk::start(b);
        talk.receive(&capable()).unwrap();
        talk.receive(&json!({"id": 2, "result": {"sessionId": "s"}}))
            .unwrap();
        talk
    }

    #[test]
    fn a_new_session_with_the_browser() {
        assert!(!format!("{:?}", browser()).contains("t0ken"));
        let (mut talk, _) = Talk::start(Some(browser()));
        let step = talk.receive(&capable()).unwrap();
        assert_eq!(
            step.send[0]["params"]["mcpServers"],
            json!([{"type": "http", "name": "ferrite", "url": "http://127.0.0.1:4000/mcp",
                    "headers": [{"name": "Authorization", "value": "Bearer t0ken"}]}])
        );
        let mut talk = open_capable(Some(browser()));
        // It has the browser: no need to load it again.
        assert_eq!(
            talk.command(with_browser("a")).send[0]["method"],
            "session/prompt"
        );
        let (mut talk, _) = Talk::start(Some(browser()));
        let old = talk.receive(&json!({"id": 1, "result": {}}));
        assert!(old.unwrap_err().contains("cannot be given the browser"));
    }

    #[test]
    fn the_browser_is_added_to_an_open_session() {
        let mut talk = open_capable(None);
        let step = talk.command(with_browser("go"));
        assert_eq!(step.send[0]["method"], "session/load");
        assert_eq!(step.send[0]["params"]["sessionId"], "s");
        assert_eq!(step.send[0]["params"]["mcpServers"][0]["name"], "ferrite");
        // The replay is not shown, and nothing can be allowed meanwhile.
        let old = json!({"method": "session/update", "params": {"sessionId": "s", "update":
            {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "old"}}}});
        assert!(talk.receive(&old).unwrap().events.is_empty());
        let step = ask_permission(&mut talk, "s", options());
        assert!(step.events.is_empty() && step.send[0]["result"]["outcome"].is_object());
        let step = talk.receive(&json!({"id": 3, "result": {}})).unwrap();
        assert_eq!(step.send[0]["params"]["prompt"][0]["text"], "go");
        assert_eq!(talk.receive(&old).unwrap().events.len(), 1);
        talk.receive(&json!({"id": 4, "result": {}})).unwrap();
        assert_eq!(
            talk.command(with_browser("more")).send[0]["method"],
            "session/prompt"
        );
    }

    #[test]
    fn adding_the_browser_can_be_stopped_or_fail() {
        let mut talk = open_capable(None);
        talk.command(with_browser("go"));
        assert!(talk.command(Command::Cancel).send.is_empty());
        let step = talk.receive(&json!({"id": 3, "result": {}})).unwrap();
        assert!(step.send.is_empty());
        assert!(matches!(step.events[..], [Event::Unsent(None)]));
        let mut talk = open_capable(None);
        talk.command(with_browser("go"));
        let step = talk
            .receive(&json!({"id": 3, "error": {"message": "no"}}))
            .unwrap();
        assert!(matches!(&step.events[..], [Event::Unsent(Some(e))] if e == "no"));
        assert_eq!(
            talk.command(prompt("x")).send[0]["method"],
            "session/prompt"
        );
        // A goose without the capability.
        let mut talk = open();
        let step = talk.command(with_browser("go"));
        assert!(step.send.is_empty() && matches!(step.events[..], [Event::Unsent(Some(_))]));
        assert_eq!(talk.command(prompt("x")).send.len(), 1);
    }

    fn ask_permission(talk: &mut Talk, session: &str, options: Value) -> Step {
        talk.receive(&json!({"id": 7, "method": "session/request_permission",
            "params": {"sessionId": session, "toolCall": {"toolCallId": "t"}, "options": options}}))
            .unwrap()
    }

    fn options() -> Value {
        json!([{"optionId": "a1", "kind": "allow_once"},
               {"optionId": "a2", "kind": "allow_always"},
               {"optionId": "r1", "kind": "reject_once"}])
    }

    fn outcome(talk: &mut Talk, permission: &Permission, allow: bool) -> Value {
        let permission = permission.clone();
        let step = talk.command(Command::Answer { permission, allow });
        step.send[0]["result"]["outcome"].clone()
    }

    #[test]
    fn prompts_and_their_ends() {
        let mut talk = open();
        let step = talk.command(prompt("hi"));
        assert_eq!(step.send[0]["params"]["prompt"][0]["text"], "hi");
        let step = talk.command(prompt("again"));
        assert!(step.send.is_empty() && matches!(step.events[..], [Event::Failed(_)]));
        assert_eq!(
            talk.command(Command::Cancel).send[0]["method"],
            "session/cancel"
        );
        let step = talk
            .receive(&json!({"id": 3, "result": {"stopReason": "cancelled"}}))
            .unwrap();
        assert!(matches!(step.events[..], [Event::Ended { stopped: true }]));
        assert!(talk.command(Command::Cancel).send.is_empty());
        talk.command(prompt("x"));
        let step = talk
            .receive(&json!({"id": 4, "error": {"message": "Internal error", "data": "no net"}}))
            .unwrap();
        assert!(matches!(&step.events[..], [Event::Failed(e)] if e == "Internal error: no net"));
    }

    #[test]
    fn a_failed_start_ends_the_connection() {
        let (mut talk, _) = Talk::start(None);
        assert!(talk
            .receive(&json!({"id": 1, "error": {"message": "no"}}))
            .is_err());
    }

    #[test]
    fn other_requests_are_refused() {
        let mut talk = open();
        let step = talk
            .receive(&json!({"id": "x", "method": "fs/read_text_file", "params": {}}))
            .unwrap();
        assert_eq!(step.send[0]["id"], "x");
        assert_eq!(step.send[0]["error"]["code"], -32601);
    }

    #[test]
    fn updates_of_this_session() {
        let mut talk = open();
        let mut update = |session: &str, update: Value| {
            talk.receive(&json!({"method": "session/update",
                "params": {"sessionId": session, "update": update}}))
                .unwrap()
                .events
        };
        let chunk = json!({"sessionUpdate": "agent_message_chunk",
                           "content": {"type": "text", "text": "Hej"}});
        assert!(matches!(&update("s", chunk.clone())[..], [Event::Text(t)] if t == "Hej"));
        assert!(update("other", chunk).is_empty());
        let call =
            json!({"sessionUpdate": "tool_call", "toolCallId": "t1", "title": "unit status"});
        assert!(matches!(&update("s", call)[..], [Event::Tool { id, .. }] if id == "t1"));
        let failed =
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "failed"});
        assert!(matches!(&update("s", failed)[..], [Event::ToolFailed(id)] if id == "t1"));
        let done =
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "completed"});
        assert!(update("s", done).is_empty());
    }

    #[test]
    fn permission_is_once_or_not_at_all() {
        let mut talk = open();
        let step = ask_permission(&mut talk, "s", options());
        let [Event::Permission(p)] = &step.events[..] else {
            panic!("no permission");
        };
        assert_eq!(outcome(&mut talk, p, true)["optionId"], "a1");
        assert_eq!(outcome(&mut talk, p, false)["optionId"], "r1");
        // Only "always" offered: nothing is allowed.
        let step = ask_permission(
            &mut talk,
            "s",
            json!([{"optionId": "a2", "kind": "allow_always"}]),
        );
        let [Event::Permission(p)] = &step.events[..] else {
            panic!("no permission");
        };
        assert!(!p.can_allow());
        assert_eq!(outcome(&mut talk, p, true), json!({"outcome": "cancelled"}));
        assert_eq!(
            outcome(&mut talk, p, false),
            json!({"outcome": "cancelled"})
        );
    }

    #[test]
    fn permission_for_another_session_is_cancelled() {
        let mut talk = open();
        let step = ask_permission(&mut talk, "other", options());
        assert!(step.events.is_empty());
        assert_eq!(step.send[0]["result"]["outcome"]["outcome"], "cancelled");
    }

    #[test]
    fn long_arguments_are_cut() {
        let cut = short(&"å".repeat(700));
        assert!(cut.ends_with(" …"));
        assert_eq!(cut.chars().count(), MAX_ARGS_SHOWN + 2);
    }
}
