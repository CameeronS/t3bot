//! T3Bot's windows. Everything they show comes from `bot`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bot;
#[cfg(debug_assertions)]
mod demo;
mod elevenlabs;
mod menus;
mod pictures;
#[cfg(target_os = "macos")]
mod swift;
mod update;
mod view;
mod voice;
mod windows;

use std::{
    sync::{
        Arc, Mutex, OnceLock,
        mpsc::{Sender, channel},
    },
    thread,
};

use rfd::AsyncFileDialog;
use tauri::{AppHandle, Emitter, Manager, State, Url, WebviewWindow};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, ShortcutState};

use crate::{
    bot::{Attachment, Bot, Change},
    view::{Act, View},
};

#[tauri::command]
fn view(bot: State<Bot>) -> View {
    bot.view()
}

#[tauri::command]
fn act(bot: State<Bot>, act: Act) {
    bot.act(act)
}

#[tauri::command]
fn open_window(app: AppHandle, what: &str) {
    if what == "settings" { windows::settings(&app) } else { windows::chat(&app) }
}

#[tauri::command]
fn show_sidebar(window: WebviewWindow, is_shown: bool) {
    windows::show_sidebar(&window, is_shown)
}

#[tauri::command]
fn open_bar_menu(app: AppHandle, what: &str) {
    _ = menus::open_on_bar(&app, what);
}

#[tauri::command]
fn close_bar(app: AppHandle) {
    windows::close_bar(&app)
}

fn pictures_dialog(window: &WebviewWindow) -> AsyncFileDialog {
    let kinds = ["png", "jpg", "jpeg", "gif", "webp", "tif", "tiff", "bmp"];
    AsyncFileDialog::new().set_parent(window).add_filter("Images", &kinds)
}

#[tauri::command]
async fn pick_images(window: WebviewWindow) {
    if let Some(files) = pictures_dialog(&window).pick_files().await {
        window.state::<Bot>().attach(files.into_iter().map(|it| Attachment::File(it.into())).collect());
    }
}

#[tauri::command]
async fn pick_icon(window: WebviewWindow, bot: String) {
    if let Some(file) = pictures_dialog(&window).pick_file().await {
        window.state::<Bot>().choose_icon(bot, file.into());
    }
}

#[tauri::command]
fn paste_image(bot: State<Bot>, name: String, data: Vec<u8>) {
    bot.attach(vec![Attachment::Pasted { name, data }]);
}

#[tauri::command]
fn open_link(address: String) {
    if let Ok(address) = Url::parse(&address)
        && matches!(address.scheme(), "https" | "http")
    {
        _ = open::that_detached(address.as_str());
    }
}

#[tauri::command]
fn copy(text: String) -> Result<(), String> {
    arboard::Clipboard::new().and_then(|mut it| it.set_text(text)).map_err(|error| error.to_string())
}

#[tauri::command]
fn open_microphone_settings() {
    let mac = "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone";
    _ = open::that_detached(if cfg!(target_os = "macos") { mac } else { "ms-settings:privacy-microphone" });
}

#[tauri::command]
fn show_microphone_modes() {
    #[cfg(target_os = "macos")]
    unsafe {
        #[link(name = "AVFoundation", kind = "framework")]
        unsafe extern "C" {}
        const MICROPHONE_MODES: isize = 2;
        let _: () = objc2::msg_send![objc2::class!(AVCaptureDevice), showSystemUserInterface: MICROPHONE_MODES];
    }
}

/// Passes on what happened to the bots.
fn react(app: &AppHandle, change: Change) {
    let to = app.clone();
    _ = app.run_on_main_thread(move || match change {
        Change::View(view) => {
            _ = to.emit("view", &*view);
            _ = menus::show(&to, &view, false);
            windows::show_icon(&to, &view);
            windows::follow_call(&to, view.is_hands_free);
            windows::follow_theme(&to, view.theme);
            windows::follow_locked(&to, &view);
            follow_recording(&to, view.is_recording());
        }
        Change::Level(level) => _ = to.emit("level", level),
        Change::Heard => play_heard(),
        Change::Open(address) => open_link(address),
        Change::Front => windows::chat(&to),
        Change::Alert => windows::flash(&to),
        #[cfg(feature = "direct")]
        Change::Quit => to.exit(0),
    });
}

/// The sound that tells the user straight away that they were heard.
fn play_heard() {
    #[cfg(target_os = "macos")]
    if let Some(sound) = objc2_app_kit::NSSound::soundNamed(objc2_foundation::ns_string!("Pop")) {
        sound.setVolume(0.35);
        sound.play();
    }
}

/// Has the system tell the app about these keys, also while another app is in front. It waits for the main thread.
fn listen_for(app: &AppHandle, keys: Option<&str>) -> bool {
    let hotkey = app.global_shortcut();
    _ = hotkey.unregister_all();
    let is_given = keys.is_none_or(|keys| hotkey.register(keys).is_ok());
    *HOTKEY.lock().unwrap() = keys.filter(|_| is_given).unwrap_or_default().into();
    is_given
}

static HOTKEY: Mutex<String> = Mutex::new(String::new());

/// While recording, Escape calls it off from any app. The rest of the time other apps need that key.
fn follow_recording(app: &AppHandle, is_recording: bool) {
    static CHANGES: OnceLock<Sender<bool>> = OnceLock::new();
    // Not on the main thread, which registering waits for, and on only one, so the last change wins.
    let changes = CHANGES.get_or_init(|| {
        let (changes, changed) = channel();
        let app = app.clone();
        thread::spawn(move || {
            let mut taken = vec![];
            for is_recording in changed {
                if is_recording != taken.is_empty() {
                    continue;
                }
                let keys = app.global_shortcut();
                taken.drain(..).for_each(|key: String| _ = keys.unregister(key.as_str()));
                if is_recording {
                    taken = escapes(&HOTKEY.lock().unwrap().clone());
                    taken.retain(|key| keys.register(key.as_str()).is_ok());
                }
            }
        });
        changes
    });
    _ = changes.send(is_recording);
}

/// Escape by itself, and together with what's held down for the hotkey.
fn escapes(hotkey: &str) -> Vec<String> {
    let (held, key) = hotkey.rsplit_once('+').unwrap_or_default();
    let keys = if held.is_empty() { vec!["Escape".into()] } else { vec!["Escape".into(), format!("{held}+Escape")] };
    // Someone may have Escape in the hotkey itself.
    if key == "Escape" { vec![] } else { keys }
}

fn main() {
    #[cfg(debug_assertions)]
    let demo = {
        let args: Vec<String> = std::env::args().collect();
        let value = |flag: &str| args.iter().position(|it| it == flag).and_then(|at| args.get(at + 1));
        if let Some(file) = value("--demos") {
            std::fs::write(file, serde_json::to_vec(&demo::shots()).unwrap()).unwrap();
            return;
        }
        if let Some(folder) = value("--make-icons") {
            return bot::make_app_icons(std::path::Path::new(folder)).unwrap();
        }
        if args.iter().any(|it| it == "--try-line") {
            return voice::line::try_out().unwrap_or_else(|error| println!("{error}"));
        }
        value("--demo").map(|name| demo::shots().into_iter().find(|it| it.name == name).expect("a demo with that name"))
    };
    let app = tauri::Builder::default().plugin(tauri_plugin_single_instance::init(|app, _, _| react(app, Change::Front)));
    let hotkey = tauri_plugin_global_shortcut::Builder::new().with_handler(|app, keys, event| {
        let is_escape = keys.key == Code::Escape && !HOTKEY.lock().unwrap().ends_with("Escape");
        app.state::<Bot>().act(match event.state {
            ShortcutState::Pressed if is_escape => Act::CancelRecording,
            ShortcutState::Released if is_escape => return,
            ShortcutState::Pressed => Act::Talk,
            ShortcutState::Released => Act::SendRecording,
        });
    });
    let app = app.plugin(hotkey.build()).plugin(tauri_plugin_updater::Builder::new().build());
    #[cfg(windows)]
    let app = {
        use tauri_plugin_window_state::{Builder, StateFlags};
        let flags = StateFlags::SIZE | StateFlags::POSITION | StateFlags::MAXIMIZED;
        app.plugin(Builder::new().with_state_flags(flags).with_filter(|window| window == "main").build())
    };
    let app = app
        .register_uri_scheme_protocol("t3bot", |context, request| {
            pictures::answer(&context.app_handle().state::<Bot>(), request.uri().path())
        })
        .invoke_handler(tauri::generate_handler![
            view,
            act,
            open_window,
            open_bar_menu,
            close_bar,
            show_sidebar,
            pick_images,
            pick_icon,
            paste_image,
            open_link,
            copy,
            open_microphone_settings,
            show_microphone_modes,
            elevenlabs::elevenlabs_settings,
            elevenlabs::set_elevenlabs,
            elevenlabs::forget_elevenlabs,
            update::update_state,
            update::install_update
        ])
        .on_menu_event(|app, event| menus::choose(app, &event.id().0))
        .on_window_event(windows::on_event)
        .setup(move |app| {
            let app = app.handle();
            #[cfg(target_os = "macos")]
            app.set_menu(menus::menu_bar(app)?)?;
            #[cfg(debug_assertions)]
            if let Some(shot) = demo {
                return show_demo(app, shot);
            }
            let (to, system) = (app.clone(), app.clone());
            let elevenlabs = elevenlabs::start(app);
            let bot = Bot::start(Arc::new(move |keys| listen_for(&system, keys)), move |change| react(&to, change), elevenlabs);
            let view = bot.view();
            app.manage(bot);
            update::start(app);
            menus::show(app, &view, false)?;
            windows::make_bar(app)?;
            Ok(windows::open_chat(app)?)
        })
        .build(tauri::generate_context!())
        .unwrap();
    app.run(|_app, _event| {
        // A click on the Dock icon.
        #[cfg(target_os = "macos")]
        if let tauri::RunEvent::Reopen { .. } = _event {
            windows::chat(_app);
        }
    });
}

/// Shows one screen in a made-up state.
#[cfg(debug_assertions)]
fn show_demo(app: &AppHandle, shot: demo::Shot) -> Result<(), Box<dyn std::error::Error>> {
    let page = serde_json::to_value(&shot)?;
    app.manage(Bot::showing(shot.view.clone()));
    app.manage(windows::Demo(page.clone()));
    menus::show(app, &shot.view, false)?;
    windows::make_bar(app)?;
    match page["page"].as_str() {
        Some("bar") => windows::show_bar(app),
        Some("settings") => windows::settings(app),
        _ => windows::open_chat(app)?,
    }
    windows::show_icon(app, &shot.view);
    windows::follow_call(app, shot.view.is_hands_free);
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn escape_also_counts_while_the_hotkey_is_held() {
        assert_eq!(super::escapes("Control+Alt+Space"), ["Escape", "Control+Alt+Escape"]);
        assert_eq!(super::escapes("F5"), ["Escape"]);
        assert!(super::escapes("Control+Escape").is_empty());
    }
}
