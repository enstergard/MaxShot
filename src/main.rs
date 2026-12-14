mod capture;
mod document;
mod editor;
mod geometry;

use std::{env, path::PathBuf, process::ExitCode, time::Duration};

use anyhow::{Context, Result};
use gtk::{gdk, glib};

use crate::{capture::Layout, document::Document};

const APP_ID: &str = "local.maxshot.Maxshot";
const HELP: &str = "MaxShot — скриншоты и пометки на Wayland

  maxshot                Выделить область в MaxShot
  maxshot --region       Выделить область в MaxShot (как без флага)
  maxshot --full         Открыть редактор с выделением всех мониторов
  maxshot --full PATH    Снять все мониторы и сохранить PNG в новый файл
  maxshot --open PATH    Открыть PNG в редакторе
  maxshot --version      Показать версию
  maxshot --help         Показать справку";

enum Mode {
    Region,
    Full(Option<PathBuf>),
    Open(PathBuf),
}

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    let first = args.next();
    let result = match (
        first.as_deref().and_then(std::ffi::OsStr::to_str),
        args.next(),
        args.next(),
    ) {
        (None, None, None) if first.is_none() => run(Mode::Region),
        (Some("--region"), None, None) => run(Mode::Region),
        (Some("--full"), None, None) => run(Mode::Full(None)),
        (Some("--help" | "-h"), None, None) => {
            println!("{HELP}");
            Ok(())
        }
        (Some("--version" | "-V"), None, None) => {
            println!("MaxShot {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        (Some("--full"), Some(path), None) => run(Mode::Full(Some(path.into()))),
        (Some("--open"), Some(path), None) => run(Mode::Open(path.into())),
        _ => {
            eprintln!("{HELP}");
            return ExitCode::from(2);
        }
    };
    if let Err(error) = result {
        eprintln!("MaxShot: {error:#}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn run(mode: Mode) -> Result<()> {
    glib::set_prgname(Some(APP_ID));
    glib::set_application_name("MaxShot");
    // Use the Wayland outputs and their native scaling for capture and selection.
    if !matches!(mode, Mode::Open(_)) {
        gdk::set_allowed_backends("wayland");
    }
    gtk::init().context("Не удалось подключиться к графическому сеансу")?;
    let display = gdk::Display::default().context("Нет активного дисплея")?;
    gtk::Settings::for_display(&display).set_gtk_application_prefer_dark_theme(true);
    let show_error = matches!(mode, Mode::Region | Mode::Full(None));
    let result = match mode {
        Mode::Open(path) => editor::run(
            Document::new(capture::open_png(&path)?, true),
            None,
            &display,
        ),
        Mode::Region => capture_and_edit(false, None, &display),
        Mode::Full(path) => capture_and_edit(true, path, &display),
    };
    if let Err(error) = &result {
        // A launcher has no terminal, so display capture failures in the desktop session.
        if show_error && !std::io::IsTerminal::is_terminal(&std::io::stderr()) {
            let dialog = gtk::AlertDialog::builder()
                .message("Не удалось открыть снимок")
                .detail(format!("{error:#}"))
                .buttons(["Закрыть"])
                .build();
            let _ = glib::MainContext::default().block_on(dialog.choose_future(gtk::Window::NONE));
        }
    }
    result
}

fn capture_and_edit(
    select_all: bool,
    output: Option<PathBuf>,
    display: &gdk::Display,
) -> Result<()> {
    if output.is_none() && capture::is_gnome() && env::var_os("GIO_LAUNCHED_DESKTOP_FILE").is_some()
    {
        // The application menu can still be fading out in the compositor after launch.
        glib::MainContext::default().block_on(glib::timeout_future(Duration::from_millis(450)));
    }
    let layout = Layout::read(display)?;
    let Some(image) = capture::desktop(layout.bounds)? else {
        return Ok(());
    };
    anyhow::ensure!(
        Layout::read(display)? == layout,
        "Конфигурация экранов изменилась во время съёмки. Повторите захват."
    );
    let doc = Document::new(image, select_all);
    layout.validate(doc.bounds)?;
    match output {
        Some(path) => {
            let parent = path
                .parent()
                .filter(|dir| !dir.as_os_str().is_empty())
                .unwrap_or(std::path::Path::new("."));
            let mut file = tempfile::NamedTempFile::new_in(parent)?;
            std::io::Write::write_all(&mut file, &doc.png()?)?;
            file.persist_noclobber(&path)
                .with_context(|| format!("Не удалось записать {}", path.display()))?;
            println!("{} × {} → {}", doc.bounds.w, doc.bounds.h, path.display());
            Ok(())
        }
        None => editor::run(doc, Some(layout), display),
    }
}
