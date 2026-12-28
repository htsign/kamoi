//! kamoi: snaps windows when they are dropped, shows their size while they are resized, and dims the displays not in use.
//!
//! One program in three roles. `kamoi --background` is the resident part (`win::engine`), which draws nothing but the size and
//! the shade. `kamoi --menu <x> <y>` shows the desktop menu at that point of the screen and ends when it closes. Started any
//! other way it opens the settings window, and starts the resident part first if it does not run. Each is a process of its own,
//! so that the resident one never loads a GUI toolkit or OpenGL. `kamoi --quit` ends all of them (build.cmd replaces the program
//! that way). The remaining arguments belong to `win::admin`.

#![cfg_attr(not(test), windows_subsystem = "windows")]
// On other systems only the parts without Windows in them are compiled, for their tests.
#![cfg_attr(not(windows), allow(dead_code))]

mod config;
mod double_click;
mod geometry;
mod launch;
mod menu;
mod menu_edit;
#[cfg(windows)]
mod settings_ui;
mod standard_menu;
mod tab;
#[cfg(windows)]
mod win;

#[cfg(windows)]
const BACKGROUND_ARG: &str = "--background";
#[cfg(windows)]
const SETTINGS_ARG: &str = "--settings";
#[cfg(windows)]
const QUIT_ARG: &str = "--quit";
/// The resident part as the scheduled task starts it. Not `--background`, which hands over to that task: should the task ever
/// start without administrator rights, the two would start each other without end.
#[cfg(windows)]
const TASK_ARG: &str = "--task";
#[cfg(windows)]
const ADMIN_ON_ARG: &str = "--admin-on";
#[cfg(windows)]
const ADMIN_OFF_ARG: &str = "--admin-off";
#[cfg(windows)]
const MENU_ARG: &str = "--menu";

#[cfg(windows)]
fn config_path() -> std::path::PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    config::path_for(exe.parent().unwrap_or(std::path::Path::new(".")))
}

/// Shows the desktop menu at `at` and carries out what is chosen.
#[cfg(windows)]
fn show_menu(at: menu::Point) -> Result<(), String> {
    use menu::Renderer;
    // (the menu only says that the file cannot be read: a dialog here would come up at every double click)
    let content = match config::Config::load(&config_path()) {
        Ok(config) => menu::Menu::new(config.desktop_menu.items.as_deref().unwrap_or_default()),
        Err(_) => menu::Menu::unreadable(),
    };
    let content = std::rc::Rc::new(std::cell::RefCell::new(content));
    let Some(choice) = win::popup::StandardMenu.show(content.clone(), at)? else { return Ok(()) };
    match content.borrow().source(choice.item) {
        Some(item) => win::actions::perform(item, choice.action),
        None => Ok(()),
    }
}

#[cfg(windows)]
fn main() {
    // (rustyfiles opens an add-on with arguments of its own, such as `--theme dark`: those mean the settings window too)
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some(BACKGROUND_ARG) if win::admin::hand_over() => Ok(()),
        Some(BACKGROUND_ARG | TASK_ARG) => win::engine::run(),
        Some(arg @ (ADMIN_ON_ARG | ADMIN_OFF_ARG)) => win::admin::main(arg == ADMIN_ON_ARG, args.get(1).map_or("", String::as_str)),
        Some(QUIT_ARG) => win::quit(),
        Some(MENU_ARG) => menu::position(&args[1..]).map_or(Ok(()), show_menu),
        _ => settings_ui::run(),
    };
    if let Err(e) = result {
        // (`--quit` has to end the menu's process also while this message is up)
        win::popup::end_process_on_close();
        rfd::MessageDialog::new().set_level(rfd::MessageLevel::Error).set_title("kamoi").set_description(e).show();
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("kamoi runs on Windows only");
    std::process::exit(1);
}

#[cfg(all(test, windows))]
mod icon_tests {
    const ICO: &[u8] = include_bytes!("../assets/icon.ico");

    #[test]
    fn the_icon_has_every_size_as_a_png_of_that_size() {
        let count = u16::from_le_bytes([ICO[4], ICO[5]]) as usize;
        let sizes: Vec<u32> = ICO[6..6 + 16 * count]
            .chunks(16)
            .map(|e| {
                let at = u32::from_le_bytes(e[12..16].try_into().unwrap()) as usize;
                let png = &ICO[at..];
                assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
                let width = u32::from_be_bytes(png[16..20].try_into().unwrap());
                assert_eq!(width, if e[0] == 0 { 256 } else { u32::from(e[0]) });
                width
            })
            .collect();
        assert_eq!(sizes, [16, 20, 24, 32, 40, 48, 64, 256]);
    }
}
