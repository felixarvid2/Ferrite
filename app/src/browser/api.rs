//! JSON API for the UI strip and internal pages (`ferrite://…/api/<cmd>`).
//! Only reachable from ferrite:// documents (see `scheme`).

use super::{
    commands, confirm, downloads, groups, import, menu, passwords, permissions, reader, spellcheck,
    suggest, tabs, window, workspaces, zoom, BrowserRef, State, WinId, NEW_TAB_URL,
};
use anyhow::{anyhow, bail, Context, Result};
use cef::*;
use ferrite_core::color_theme::ColorTheme;
use ferrite_core::commands::Command;
use ferrite_core::i18n::{self, tf, tr};
use ferrite_core::omnibox::{display_url, security_level};
use ferrite_core::tab_groups::Join;
use ferrite_mcp::policy::Control;
use serde_json::{json, Value};

fn arg_str<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing string argument '{key}'"))
}
fn arg_i64(args: &Value, key: &str) -> Result<i64> {
    args.get(key)
        .and_then(Value::as_i64)
        .ok_or_else(|| anyhow!("missing integer argument '{key}'"))
}
fn arg_bool(args: &Value, key: &str) -> bool {
    args.get(key).and_then(Value::as_bool).unwrap_or(false)
}

pub fn window_snapshot(s: &State, win: WinId) -> Value {
    let Some(w) = s.windows.get(&win) else {
        return Value::Null;
    };
    let grouping = workspaces::offered(w.private, w.ai.is_some());
    let tabs: Vec<Value> = w
        .tabs
        .iter()
        .filter_map(|id| s.tabs.get(id))
        .map(|t| {
            json!({
                "id": t.id,
                "title": t.title,
                "url": t.url,
                "favicon": t.favicon,
                "loading": t.loading,
                "pinned": t.pinned,
                "group": t.group,
                "crashed": t.crashed,
                "closing": t.closing,
                "sleeping": t.browser.is_none() && t.view.is_none(),
                "media": t.media_video || t.media_audio,
                "ai": match t.ai {
                    Control::None => Value::Null,
                    Control::Own => json!("own"),
                    Control::Shared => json!("shared"),
                },
            })
        })
        .collect();
    let active = w.active.and_then(|a| s.tabs.get(&a));
    let nav = active.map(|t| {
        let bookmarked = !w.private
            && !t.url.is_empty()
            && s.db
                .find_bookmarks_by_url(&t.url)
                .map(|b| !b.is_empty())
                .unwrap_or(false);
        json!({
            "tab": t.id,
            "url": t.url,
            "display_url": display_url(&t.url),
            "security": if t.reader.is_some() {
                json!("reader")
            } else if t.cert_error || t.secure == Some(false) {
                json!("error")
            } else {
                serde_json::to_value(security_level(&t.url)).unwrap_or_default()
            },
            "loading": t.loading,
            "progress": t.progress,
            "can_back": t.can_back,
            "can_forward": t.can_forward,
            "zoom": t.zoom_percent,
            "zoom_default": t.zoom_default,
            "reader": t.reader.is_some(),
            "readerable": t.readerable && reader::offered(s, t.id),
            "bookmarked": bookmarked,
            "find": t.find,
            "crashed": t.crashed,
        })
    });
    let bookmarks_bar = if s.settings.show_bookmarks_bar {
        s.db.bookmark_children(ferrite_core::bookmarks::BOOKMARKS_BAR)
            .map(|v| serde_json::to_value(v).unwrap_or_default())
            .unwrap_or_default()
    } else {
        Value::Null
    };
    let blocking = active.filter(|t| t.reader.is_none()).map(|t| {
        let site = ferrite_core::blocker::site_key(&t.url);
        let excepted = ferrite_core::blocker::is_exception(&s.settings.adblock_exceptions, &t.url);
        json!({
            "global": s.settings.adblock_enabled,
            "enabled": s.settings.adblock_enabled && site.is_some() && !excepted,
            "count": t.browser.as_ref().map_or(0, |b| super::handlers::blocked_count(b.identifier())),
            "site": site,
        })
    });
    let prompts: Vec<Value> = w
        .prompts
        .iter()
        .filter(|p| Some(p.tab) == w.active)
        .map(|p| json!({ "id": p.id, "origin": p.origin, "permissions": p.permissions }))
        .collect();
    json!({
        "win": win,
        "private": w.private,
        "ai_window": w.ai.is_some(),
        "edition": if ferrite_mcp::edition::MCP_EDITION { "mcp" } else { "standard" },
        "theme": s.settings.theme,
        "color_theme": s.settings.color_theme,
        "tabs": tabs,
        "groups": w.groups,
        "workspaces": grouping.then(|| json!({
            "list": s.workspaces.list,
            "current": w.workspace,
            "colors": ferrite_core::workspaces::COLORS,
        })),
        "confirm": w.confirm.as_ref().map(|c| c.json()),
        "active": w.active,
        "nav": nav,
        "bookmarks_bar": bookmarks_bar,
        "prompts": prompts,
        "blocking": blocking,
        "downloads": { "active": s.downloads.active_count(), "progress": s.downloads.progress() },
        "closed_tabs": w.closed_tabs.len(),
        "frameless": !s.settings.system_titlebar,
        "vertical_tabs": w.side_view.is_some(),
        "reader_prefs": active
            .filter(|t| t.reader.is_some())
            .map(|_| reader::prefs(s, w.private)),
        "passwords": active.map_or(0, |t| {
            if t.ai == Control::None && t.reader.is_none() { s.passwords.count_for(&t.url) } else { 0 }
        }),
        "pass_save": passwords::prompt_json(s, w.active),
        "agent": super::agent::offered(w.private, w.ai.is_some()).then_some(w.agent.open),
        "extensions": super::extensions::shown(s, win).then_some(s.extensions.list.len()),
        "maximized": w.window.as_ref().is_some_and(|w| w.is_maximized() != 0),
    })
}

/// Commands only the UI strip may send.
const UI_ONLY: &[&str] = &[
    "window",
    "set_height",
    "menu",
    "extensions_menu",
    "extension_click",
    "extension_menu",
    "tab_menu",
    "activate_tab",
    "move_tab",
    "pin_tab",
    "permission",
    "password_menu",
    "blocking_menu",
    "pass_save_answer",
    "ai_stop",
    "workspace_menu",
    "workspace_switch",
    "workspace_save",
    "workspace_delete",
    "move_to_workspace",
    "group_menu",
    "group_tab",
    "group_toggle",
    "group_save",
    "group_move",
    "confirm",
    "reader_prefs",
    "suggest_prepare",
    "suggest_show",
    "suggest_hide",
];

/// Reject tab ids that belong to another window (or to no tab at all).
fn tab_in_window(s: &State, win: WinId, tab: u32) -> Result<u32> {
    if s.tabs.get(&tab).map(|t| t.win) == Some(win) {
        Ok(tab)
    } else {
        bail!("tab not in this window")
    }
}

pub fn handle(s: &mut State, browser_id: i32, command: &str, args: Value) -> Result<Value> {
    let caller = *s
        .browsers
        .get(&browser_id)
        .ok_or_else(|| anyhow!("unknown caller"))?;
    let win = s
        .win_of_browser(browser_id)
        .ok_or_else(|| anyhow!("caller has no window"))?;
    let is_ui = matches!(caller, BrowserRef::Ui(_));
    let is_side = s
        .windows
        .get(&win)
        .and_then(|w| w.side_browser.as_ref())
        .is_some_and(|b| b.identifier() == browser_id);
    // The agent's panel shows text written by a model that has read web pages:
    // it gets its own commands and no others, and nobody else gets those.
    if matches!(caller, BrowserRef::Agent(_)) != command.starts_with("agent_")
        || matches!(caller, BrowserRef::Extension(_))
    {
        bail!("'{command}' is not available here");
    }
    if let Some(command) = command.strip_prefix("agent_") {
        return super::agent::handle(s, win, command, &args);
    }
    // The suggestion list shows addresses and titles from history: like the
    // agent's panel it gets its own commands and no others.
    if matches!(caller, BrowserRef::Suggest(_)) {
        return match command.strip_prefix("suggest_") {
            Some(command) => suggest::handle(s, win, command, &args),
            None => bail!("'{command}' is not available here"),
        };
    }
    if UI_ONLY.contains(&command) && !is_ui {
        bail!("'{command}' is only available to the browser UI");
    }
    let private = s.is_private(win);
    let active = s.active_tab(win);
    let tab_arg =
        |args: &Value| -> Option<u32> { args.get("tab").and_then(Value::as_u64).map(|t| t as u32) };

    Ok(match command {
        // ---- UI strip -------------------------------------------------
        "ready" => {
            if let Some(w) = s.windows.get_mut(&win) {
                w.ui_ready = true;
            }
            super::extension_hub::toolbar_loaded(s, win);
            s.mark_dirty(win);
            window_snapshot(s, win)
        }
        "state" => window_snapshot(s, win),
        "window" => {
            window::window_action(s, win, arg_str(&args, "action")?);
            Value::Null
        }
        "set_height" if is_side => Value::Null,
        "set_height" => {
            window::set_ui_height(s, win, arg_i64(&args, "height")? as i32);
            Value::Null
        }
        "navigate" => {
            let input = arg_str(&args, "input")?.to_string();
            let tab = tab_arg(&args).or(active).context("no tab")?;
            let tab = tab_in_window(s, win, tab)?;
            if arg_bool(&args, "new_tab") {
                let url = s.resolve_input(&input);
                tabs::new_tab(s, win, &url, tabs::NewTab::foreground());
            } else {
                tabs::navigate(s, tab, &input);
            }
            Value::Null
        }
        "open_url" => {
            let url = s.resolve_input(arg_str(&args, "url")?);
            if arg_bool(&args, "new_tab") || arg_bool(&args, "background") {
                let opts = tabs::NewTab {
                    background: arg_bool(&args, "background"),
                    opener: active,
                    ..Default::default()
                };
                tabs::new_tab(s, win, &url, opts);
            } else if let Some(tab) = match caller {
                BrowserRef::Tab(t) => Some(t),
                BrowserRef::Ui(_)
                | BrowserRef::Agent(_)
                | BrowserRef::Extension(_)
                | BrowserRef::Suggest(_) => active,
            } {
                super::mcp::user_navigates(s, tab);
                tabs::load_url(s, tab, &url);
            }
            Value::Null
        }
        "new_tab" => {
            let url = args
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or(NEW_TAB_URL)
                .to_string();
            let url = if url == NEW_TAB_URL {
                url
            } else {
                s.resolve_input(&url)
            };
            let opts = tabs::NewTab {
                background: arg_bool(&args, "background"),
                ..Default::default()
            };
            json!(tabs::new_tab(s, win, &url, opts))
        }
        "activate_tab" => {
            let tab = tab_in_window(s, win, arg_i64(&args, "tab")? as u32)?;
            tabs::activate(s, win, tab);
            Value::Null
        }
        "close_tab" => {
            let tab = tab_arg(&args).or(match caller {
                BrowserRef::Tab(t) => Some(t),
                BrowserRef::Ui(_)
                | BrowserRef::Agent(_)
                | BrowserRef::Extension(_)
                | BrowserRef::Suggest(_) => active,
            });
            if let Some(tab) = tab {
                let tab = tab_in_window(s, win, tab)?;
                tabs::close_tab(s, tab);
            }
            Value::Null
        }
        "move_tab" => {
            let tab = tab_in_window(s, win, arg_i64(&args, "tab")? as u32)?;
            // `group` (an id or null) says where a dragged tab was dropped.
            let join = match args.get("group") {
                Some(group) => Join::Set(group.as_u64().map(|g| g as u32)),
                None => Join::Infer,
            };
            tabs::move_tab(s, tab, arg_i64(&args, "index")?.max(0) as usize, join);
            Value::Null
        }
        // ---- workspaces and tab groups ------------------------------
        "workspace_menu" => {
            let (x, y) = (arg_i64(&args, "x")? as i32, arg_i64(&args, "y")? as i32);
            menu::show_workspaces(s, win, x, y, is_side);
            Value::Null
        }
        "workspace_switch" => {
            workspaces::switch(s, win, arg_i64(&args, "id")? as u32);
            Value::Null
        }
        "workspace_save" => {
            let id = args.get("id").and_then(Value::as_u64).map(|i| i as u32);
            json!(workspaces::save_from_ui(
                s,
                win,
                id,
                arg_str(&args, "name")?,
                arg_str(&args, "color")?,
                arg_bool(&args, "own_logins"),
            )?)
        }
        "workspace_delete" => {
            confirm::delete_workspace(s, win, arg_i64(&args, "id")? as u32);
            Value::Null
        }
        "move_to_workspace" => {
            let tab = tab_in_window(s, win, arg_i64(&args, "tab")? as u32)?;
            confirm::move_tab(s, tab, arg_i64(&args, "workspace")? as u32);
            Value::Null
        }
        "group_menu" => {
            let group = arg_i64(&args, "group")? as u32;
            let (x, y) = (arg_i64(&args, "x")? as i32, arg_i64(&args, "y")? as i32);
            menu::show_group_menu(s, win, group, x, y, is_side);
            Value::Null
        }
        "group_tab" => {
            let tab = tab_in_window(s, win, arg_i64(&args, "tab")? as u32)?;
            if arg_bool(&args, "new") {
                json!(groups::create(s, tab))
            } else {
                let group = args.get("group").and_then(Value::as_u64);
                if workspaces::here(s, win) {
                    groups::set(s, tab, group.map(|g| g as u32));
                }
                Value::Null
            }
        }
        "group_toggle" => {
            groups::toggle(s, win, arg_i64(&args, "group")? as u32);
            Value::Null
        }
        "group_save" => {
            let group = arg_i64(&args, "group")? as u32;
            groups::update(
                s,
                win,
                group,
                arg_str(&args, "name")?,
                arg_str(&args, "color")?,
            )?;
            Value::Null
        }
        "group_move" => {
            let group = arg_i64(&args, "group")? as u32;
            groups::move_group(s, win, group, arg_i64(&args, "index")?.max(0) as usize);
            Value::Null
        }
        "confirm" => {
            let id = args.get("id").and_then(Value::as_u64).context("no id")?;
            confirm::answer(s, win, id, arg_bool(&args, "accept"));
            Value::Null
        }
        "pin_tab" => {
            let tab = tab_in_window(s, win, arg_i64(&args, "tab")? as u32)?;
            tabs::set_pinned(s, tab, arg_bool(&args, "pinned"));
            Value::Null
        }
        "duplicate_tab" => {
            if let Some(tab) = tab_arg(&args).or(active) {
                let tab = tab_in_window(s, win, tab)?;
                tabs::duplicate(s, tab);
            }
            Value::Null
        }
        "command" => {
            let cmd: Command =
                serde_json::from_value(args.get("name").cloned().unwrap_or_default())
                    .context("unknown command")?;
            commands::exec(s, win, cmd);
            Value::Null
        }
        "menu" => {
            menu::show(
                s,
                win,
                arg_i64(&args, "x")? as i32,
                arg_i64(&args, "y")? as i32,
            );
            Value::Null
        }
        "extension_click" | "extension_menu" => {
            let (x, y) = (arg_i64(&args, "x")? as i32, arg_i64(&args, "y")? as i32);
            let id = arg_str(&args, "id")?.to_string();
            if command == "extension_menu" {
                menu::show_extension(s, win, &id, x, y);
            } else {
                super::extension_hub::click(s, win, &id, x, y);
            }
            Value::Null
        }
        "extensions_menu" => {
            let (x, y) = (arg_i64(&args, "x")? as i32, arg_i64(&args, "y")? as i32);
            menu::show_extensions(s, win, x, y);
            Value::Null
        }
        "tab_menu" => {
            let tab = tab_in_window(s, win, arg_i64(&args, "tab")? as u32)?;
            menu::show_tab_menu(
                s,
                win,
                tab,
                arg_i64(&args, "x")? as i32,
                arg_i64(&args, "y")? as i32,
                is_side,
            );
            Value::Null
        }
        "password_menu" => {
            passwords::show_menu(
                s,
                win,
                arg_i64(&args, "x")? as i32,
                arg_i64(&args, "y")? as i32,
            );
            passwords::tick(s);
            Value::Null
        }
        "blocking_menu" => {
            menu::show_blocking_menu(
                s,
                win,
                arg_i64(&args, "x")? as i32,
                arg_i64(&args, "y")? as i32,
            );
            Value::Null
        }
        "ai_stop" => {
            let tab = tab_in_window(s, win, arg_i64(&args, "tab")? as u32)?;
            super::mcp::revoke_by_user(s, tab);
            Value::Null
        }
        "mcp_status" => super::mcp::status(s),
        "pass_status" => passwords::status_json(s),
        "pass_vaults" => passwords::vaults_json(s),
        "pass_save_answer" => {
            passwords::save_answer(s, win, arg_str(&args, "id")?, arg_str(&args, "action")?)?;
            Value::Null
        }
        "pass_refresh" => {
            passwords::refresh(s, true);
            passwords::status_json(s)
        }
        "find" => {
            let tab = active.context("no tab")?;
            commands::find(
                s,
                tab,
                arg_str(&args, "text")?,
                !arg_bool(&args, "backward"),
                arg_bool(&args, "next"),
            );
            Value::Null
        }
        "find_close" => {
            if let Some(tab) = active {
                commands::close_find(s, tab);
            }
            Value::Null
        }
        "focus_content" => {
            if let Some(view) = active
                .and_then(|t| s.tabs.get(&t))
                .and_then(|t| t.view.clone())
            {
                view.request_focus();
            }
            Value::Null
        }
        "suggest" => suggestions(s, win, arg_str(&args, "text")?),
        "suggest_prepare" => {
            suggest::prepare(s, win);
            Value::Null
        }
        "suggest_show" => {
            suggest::show(s, win, &args);
            Value::Null
        }
        "suggest_hide" => {
            suggest::hide(s, win);
            Value::Null
        }
        "reader_prefs" => {
            reader::set_prefs(s, win, args.get("patch").unwrap_or(&Value::Null))?;
            Value::Null
        }
        "zoom_sites" => zoom::list(s),
        "zoom_site_remove" => {
            zoom::remove(s, arg_str(&args, "host")?);
            Value::Null
        }
        "permission" => {
            permissions::decide(
                s,
                win,
                arg_i64(&args, "id")? as u64,
                arg_bool(&args, "allow"),
                arg_bool(&args, "remember"),
            );
            Value::Null
        }
        "toggle_bookmark" => json!(commands::toggle_bookmark(s, win)),

        // ---- history --------------------------------------------------
        "history_search" => {
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(300) as usize;
            serde_json::to_value(
                s.db_for(win)
                    .search_history(args.get("q").and_then(Value::as_str).unwrap_or(""), limit)?,
            )?
        }
        "history_delete" => {
            s.db_for(win).delete_visit(arg_i64(&args, "id")?)?;
            Value::Null
        }
        "history_delete_url" => {
            s.db_for(win).delete_url(arg_str(&args, "url")?)?;
            Value::Null
        }
        "history_clear" => {
            let now = ferrite_core::now_ms();
            let hour = 3_600_000;
            let from = match args.get("range").and_then(Value::as_str).unwrap_or("all") {
                "hour" => now - hour,
                "day" => now - 24 * hour,
                "week" => now - 7 * 24 * hour,
                "month" => now - 30 * 24 * hour,
                _ => 0,
            };
            if from == 0 {
                s.db_for(win).clear_history()?;
                if !s.is_ephemeral(win) {
                    zoom::clear(s);
                }
            } else {
                s.db_for(win).delete_history_range(from, now + 1)?;
            }
            Value::Null
        }

        // ---- bookmarks ------------------------------------------------
        "bookmarks_tree" => serde_json::to_value(s.db.bookmark_tree()?)?,
        "bookmark_add" => {
            let id = s.db.add_bookmark(
                arg_i64(&args, "parent")?,
                arg_str(&args, "title")?,
                arg_str(&args, "url")?,
            )?;
            s.mark_all_dirty();
            json!(id)
        }
        "bookmark_folder_add" => {
            let id =
                s.db.add_folder(arg_i64(&args, "parent")?, arg_str(&args, "title")?)?;
            s.mark_all_dirty();
            json!(id)
        }
        "bookmark_update" => {
            let url = args.get("url").and_then(Value::as_str);
            s.db.update_bookmark(arg_i64(&args, "id")?, arg_str(&args, "title")?, url)?;
            s.mark_all_dirty();
            Value::Null
        }
        "bookmark_move" => {
            s.db.move_bookmark(
                arg_i64(&args, "id")?,
                arg_i64(&args, "parent")?,
                arg_i64(&args, "index")?.max(0) as usize,
            )?;
            s.mark_all_dirty();
            Value::Null
        }
        "bookmark_delete" => {
            s.db.delete_bookmark(arg_i64(&args, "id")?)?;
            s.mark_all_dirty();
            Value::Null
        }

        // ---- downloads ------------------------------------------------
        "downloads_list" => downloads::list(s, private),
        "download_cancel" => {
            downloads::cancel(s, arg_i64(&args, "live_id")? as u32);
            Value::Null
        }
        "download_open" => {
            downloads::open_path(arg_str(&args, "path")?, arg_bool(&args, "folder"))?;
            Value::Null
        }
        "download_remove" => {
            let db = if private { &s.private_db } else { &s.db };
            db.remove_download(arg_i64(&args, "id")?)?;
            Value::Null
        }
        "downloads_clear" => {
            let db = if private { &s.private_db } else { &s.db };
            db.clear_finished_downloads()?;
            Value::Null
        }

        // ---- settings & privacy -----------------------------------------
        "settings_get" => json!({
            "settings": s.settings,
            "engines": ferrite_core::search::builtin_engines(),
            "profile": s.launch.profile,
            "profile_dir": s.paths.root,
            "private": private,
            "agent": super::agent::here(),
            "edition": if ferrite_mcp::edition::MCP_EDITION { "mcp" } else { "standard" },
            "spell_languages": ferrite_core::spell::LANGUAGES
                .iter()
                .map(|(code, _)| json!({ "code": code, "name": ferrite_core::spell::label(code) }))
                .collect::<Vec<_>>(),
            "languages": i18n::LANGUAGES
                .iter()
                .map(|(id, name)| json!({ "id": id, "name": name }))
                .collect::<Vec<_>>(),
            "color_themes": ColorTheme::all()
                .iter()
                .map(|c| json!({ "id": c.id(), "name": c.name() }))
                .collect::<Vec<_>>(),
        }),
        "settings_set" => {
            let before_look = (s.settings.theme, s.settings.color_theme);
            let before_exceptions = s.settings.adblock_exceptions.clone();
            let before_spelling = (
                s.settings.spellcheck,
                s.settings.spellcheck_languages.clone(),
            );
            let (was_pass, old_cli) = (s.settings.proton_pass, s.settings.proton_pass_cli.clone());
            s.settings
                .apply_patch(args.get("patch").unwrap_or(&Value::Null))?;
            s.save_settings();
            super::handlers::SEND_DNT.store(
                s.settings.send_do_not_track,
                std::sync::atomic::Ordering::Relaxed,
            );
            let was_blocking = super::handlers::ADBLOCK.swap(
                s.settings.adblock_enabled,
                std::sync::atomic::Ordering::Relaxed,
            );
            if s.settings.adblock_enabled && !was_blocking {
                super::handlers::start_blocker(s.paths.filter_lists.clone());
            }
            if !s.settings.adblock_enabled && was_blocking {
                let browsers: std::collections::HashMap<i32, Browser> = s
                    .tabs
                    .values()
                    .filter_map(|t| t.browser.clone())
                    .map(|b| (b.identifier(), b))
                    .collect();
                super::inject::clear_all(|id| browsers.get(&id).cloned());
            }
            if s.settings.adblock_exceptions != before_exceptions {
                super::handlers::apply_exceptions(s);
            }
            if (s.settings.theme, s.settings.color_theme) != before_look {
                super::theme::apply_to_context(s, None);
                let contexts: Vec<_> = s
                    .private_context
                    .iter()
                    .chain(s.ai_contexts.values())
                    .chain(s.ws_contexts.values())
                    .cloned()
                    .collect();
                for ctx in contexts {
                    super::theme::apply_to_context(s, Some(&ctx));
                }
            }
            if before_spelling
                != (
                    s.settings.spellcheck,
                    s.settings.spellcheck_languages.clone(),
                )
            {
                spellcheck::apply_all(s);
            }
            zoom::apply_default(s);
            reader::restyle(s);
            passwords::settings_changed(s, was_pass, &old_cli);
            super::mcp::apply_settings(s);
            s.mark_all_dirty();
            serde_json::to_value(&s.settings)?
        }
        // ---- import from other browsers ---------------------------------
        "import_sources" => import::sources()?,
        "import_status" => import::status(),
        "import_run" => {
            if private {
                bail!(tr("Import is not available in private windows"));
            }
            import::run(
                arg_str(&args, "source")?,
                arg_bool(&args, "bookmarks"),
                arg_bool(&args, "history"),
            )?
        }
        "permissions_list" => serde_json::to_value(s.db.list_permissions()?)?,
        "permission_remove" => {
            s.db.remove_permission(arg_str(&args, "origin")?, arg_str(&args, "permission")?)?;
            Value::Null
        }
        "permissions_clear" => {
            s.db.clear_permissions()?;
            Value::Null
        }
        "clear_browsing_data" => clear_browsing_data(s, win, &args)?,
        "top_sites" => {
            let db = s.db_for(win);
            json!({
                "sites": serde_json::to_value(db.suggest("", 12).unwrap_or_default())?,
                "bookmarks": serde_json::to_value(s.db.bookmark_children(ferrite_core::bookmarks::BOOKMARKS_BAR).unwrap_or_default())?,
                "private": private,
            })
        }
        "update_status" => super::updates::status(s),
        "update_check" => super::updates::check_now(s),
        "about" => json!({
            "ferrite": env!("CARGO_PKG_VERSION"),
            "edition": if ferrite_mcp::edition::MCP_EDITION { "mcp" } else { "standard" },
            "cef": runtime_version(&[0, 1, 2]),
            "chromium": runtime_version(&[4, 5, 6, 7]),
            "profile_dir": s.paths.root,
            "sandbox": !s.launch.no_sandbox,
        }),
        other => bail!("unknown command '{other}'"),
    })
}

fn suggestions(s: &State, win: WinId, text: &str) -> Value {
    let text = text.trim();
    if text.is_empty() {
        return json!({ "inline": null, "items": [] });
    }
    let db = s.db_for(win);
    let history = db.suggest(text, 8).unwrap_or_default();
    let inline = history
        .iter()
        .find_map(|h| ferrite_core::history::inline_completion(text, &h.url));
    let mut items: Vec<Value> = Vec::new();
    for b in s.db.search_bookmarks(text, 4).unwrap_or_default() {
        items.push(json!({ "kind": "bookmark", "title": b.title, "url": b.url }));
    }
    for h in history {
        if items.iter().any(|i| i["url"] == json!(h.url)) {
            continue;
        }
        items.push(json!({ "kind": "history", "title": h.title, "url": h.url }));
    }
    items.truncate(8);
    let search = s.resolve_input(&format!("?{text}"));
    let title = tf("Search for “{text}”", &[("text", &text)]);
    items.push(json!({ "kind": "search", "title": title, "url": search }));
    json!({ "inline": inline, "items": items })
}

fn clear_browsing_data(s: &mut State, win: WinId, args: &Value) -> Result<Value> {
    let ctx = if s.is_private(win) {
        s.private_context.clone()
    } else {
        request_context_get_global_context()
    };
    let ctx = ctx.context("no request context")?;
    // Workspaces with their own logins hold cookies of their own.
    let others = if s.is_private(win) {
        Vec::new()
    } else {
        workspaces::all_contexts(s)
    };
    let mut done = Vec::new();
    if arg_bool(args, "history") {
        s.db_for(win).clear_history()?;
        // Sites with a zoom of their own have been visited.
        if !s.is_ephemeral(win) {
            zoom::clear(s);
        }
        done.push("history");
    }
    if arg_bool(args, "cookies") {
        for ctx in std::iter::once(&ctx).chain(&others) {
            if let Some(cm) = ctx.cookie_manager(None) {
                cm.delete_cookies(None, None, None);
            }
        }
        done.push("cookies");
    }
    if arg_bool(args, "cache") {
        for ctx in std::iter::once(&ctx).chain(&others) {
            ctx.clear_http_cache(None);
        }
        done.push("cache");
    }
    if arg_bool(args, "site_data") && s.is_private(win) {
        // Private storage is in memory and disappears with the window; the
        // on-start marker would wipe the normal profile instead.
        done.push("site_data (private: discarded on close)");
    } else if arg_bool(args, "site_data") {
        // Chromium offers no in-process "clear all storage" call to
        // embedders; schedule removal before the next start instead.
        let _ = std::fs::write(s.paths.root.join("clear-site-data"), b"1");
        done.push("site_data (on next start)");
    }
    if arg_bool(args, "downloads") {
        s.db_for(win).clear_finished_downloads()?;
        done.push("downloads");
    }
    if arg_bool(args, "permissions") {
        s.db_for(win).clear_permissions()?;
        done.push("permissions");
    }
    Ok(json!({ "cleared": done }))
}

// Not bound by cef-rs; part of libcef's stable C API (cef_version_info.h).
extern "C" {
    fn cef_version_info(entry: std::os::raw::c_int) -> std::os::raw::c_int;
}

/// Version of the libcef actually loaded (it can differ from the headers the
/// crate was built with, e.g. with a custom codec build).
fn runtime_version(entries: &[i32]) -> String {
    entries
        .iter()
        // SAFETY: plain query of the loaded library; entries 0..=7 are valid.
        .map(|e| unsafe { cef_version_info(*e) }.to_string())
        .collect::<Vec<_>>()
        .join(".")
}
