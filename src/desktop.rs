use anyhow::Result;
use muda::{
    Menu, MenuEvent, MenuItem, PredefinedMenuItem as Item, Submenu,
    accelerator::{Accelerator, Code, Modifiers},
};
use std::{
    sync::{Arc, mpsc::channel},
    thread,
    time::{Duration, Instant},
};
use supermail::{
    app::{App, Request},
    surface,
};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    window::WindowBuilder,
};
use wry::{NewWindowResponse, WebViewBuilder};

enum EventData {
    Reply(String),
    Menu(String),
    Ready,
    Quit,
    Test(String),
    Timeout,
}

fn menu(proxy: EventLoopProxy<EventData>) -> Result<Menu> {
    let shortcut = |id: &str, title: &str, key: Code| {
        MenuItem::with_id(
            id,
            title,
            true,
            Some(Accelerator::new(Some(Modifiers::SUPER), key)),
        )
    };
    let app = Submenu::with_items(
        "Supermail",
        true,
        &[
            &Item::about(Some("About Supermail"), None),
            &Item::separator(),
            &shortcut("settings", "Settings…", Code::Comma),
            &Item::separator(),
            &Item::hide(None),
            &Item::hide_others(None),
            &Item::show_all(None),
            &Item::separator(),
            &shortcut("quit", "Quit Supermail", Code::KeyQ),
        ],
    )?;
    let file = Submenu::with_items(
        "File",
        true,
        &[
            &shortcut("new-tab", "New Tab", Code::KeyT),
            &shortcut("compose", "New Message", Code::KeyN),
            &shortcut("search", "Search Mail", Code::KeyF),
            &Item::separator(),
            &shortcut("close-tab", "Close Tab", Code::KeyW),
        ],
    )?;
    let edit = Submenu::with_items(
        "Edit",
        true,
        &[
            &Item::undo(None),
            &Item::redo(None),
            &Item::separator(),
            &Item::cut(None),
            &Item::copy(None),
            &Item::paste(None),
            &Item::select_all(None),
        ],
    )?;
    let win = Submenu::with_items(
        "Window",
        true,
        &[&Item::minimize(None), &Item::fullscreen(None)],
    )?;
    let help = Submenu::with_items(
        "Help",
        true,
        &[&MenuItem::with_id("help", "Keyboard Shortcuts", true, None)],
    )?;
    let menu = Menu::with_items(&[&app, &file, &edit, &win, &help])?;
    menu.init_for_nsapp();
    win.set_as_windows_menu_for_nsapp();
    help.set_as_help_menu_for_nsapp();
    MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
        let _ = proxy.send_event(EventData::Menu(e.id.0));
    }));
    Ok(menu)
}

pub fn launch(app: Arc<App>, check: surface::Check, started: Instant) -> Result<()> {
    let smoke = check != surface::Check::None;
    let event_loop = EventLoopBuilder::<EventData>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let window = WindowBuilder::new()
        .with_title("Supermail")
        .with_inner_size(LogicalSize::new(1260.0, 815.0))
        .with_min_inner_size(LogicalSize::new(640.0, 480.0))
        .with_visible(false)
        .build(&event_loop)?;
    let menu = menu(proxy.clone())?;
    let (inbox, queue) = channel::<String>();
    let mailbox_proxy = proxy.clone();
    thread::Builder::new()
        .name("mailbox".into())
        .spawn(move || {
            while let Ok(raw) = queue.recv() {
                if raw == "_ready" {
                    let _ = mailbox_proxy.send_event(EventData::Ready);
                    continue;
                }
                if raw == "_quit" {
                    let _ = mailbox_proxy.send_event(EventData::Quit);
                    continue;
                }
                if smoke && raw.starts_with("_test:") {
                    let _ = mailbox_proxy.send_event(EventData::Test(raw[6..].into()));
                    continue;
                }
                let Ok(request) = serde_json::from_str::<Request>(&raw) else {
                    continue;
                };
                let proxy = mailbox_proxy.clone();
                let should_spawn = request.may_wait();
                let app = app.clone();
                let process = move || {
                    let response = app.respond(request);
                    let _ = proxy.send_event(EventData::Reply(response));
                };
                if should_spawn {
                    thread::spawn(process);
                } else {
                    process();
                }
            }
        })?;
    let webview = WebViewBuilder::new()
        .with_incognito(true)
        .with_background_color((255, 255, 255, 255))
        .with_navigation_handler(|url| url == "about:blank" || url.is_empty())
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
        .with_ipc_handler(move |r| {
            let _ = inbox.send(r.into_body());
        })
        .with_html(surface::document(check))
        .build(&window)?;
    let watchdog = proxy.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_secs(if smoke { 45 } else { 5 }));
        let _ = watchdog.send_event(EventData::Timeout);
    });
    let mut shown = false;
    event_loop.run(move |event, _, control| {
        let _keep = &menu;
        *control = ControlFlow::Wait;
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                if !shown || webview.evaluate_script("window.requestClose()").is_err() {
                    *control = ControlFlow::Exit;
                }
            }
            Event::UserEvent(EventData::Menu(id)) => {
                if id == "quit" {
                    let _ = webview.evaluate_script("window.requestClose()");
                } else if let Ok(key) = serde_json::to_string(&id) {
                    let _ = webview.evaluate_script(&format!("window.menuAction({key})"));
                }
            }
            Event::UserEvent(EventData::Ready) => {
                if smoke {
                    println!(
                        "Launch to inbox DOM ready: {:.1}ms",
                        started.elapsed().as_secs_f64() * 1000.
                    );
                }
                if check == surface::Check::None {
                    window.set_visible(true);
                    window.set_focus();
                    let _ = webview.focus();
                    if std::env::args().nth(1).as_deref() == Some("--calendar") {
                        let _ = webview.evaluate_script("window.menuAction('open-calendar')");
                    }
                }
                shown = true;
            }
            Event::UserEvent(EventData::Timeout) if smoke => {
                eprintln!("WebKit self-test timed out");
                *control = ControlFlow::ExitWithCode(1);
            }
            Event::UserEvent(EventData::Timeout) if !shown => {
                window.set_visible(true);
                shown = true;
            }
            Event::UserEvent(EventData::Reply(reply)) => {
                let _ = webview.evaluate_script(&format!("window.receive({reply})"));
            }
            Event::UserEvent(EventData::Test(report)) => {
                println!("WebKit self-test: {report}");
                *control =
                    ControlFlow::ExitWithCode(if report.starts_with("PASS") { 0 } else { 1 });
            }
            Event::UserEvent(EventData::Quit) => *control = ControlFlow::Exit,
            _ => {}
        }
    });
}
