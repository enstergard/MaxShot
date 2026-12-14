mod gnome;

use std::{
    cell::RefCell,
    collections::HashMap,
    env, fs,
    io::Cursor,
    path::Path,
    process::Command,
    rc::Rc,
    time::{Duration, SystemTime},
};

use anyhow::{Context, Result, bail, ensure};
use cairo::ImageSurface;
use gtk::{gdk, gio, glib, prelude::*};

use crate::{APP_ID, geometry::Rect};

#[derive(PartialEq)]
pub struct Layout {
    pub bounds: Rect,
    pub monitors: Vec<(gdk::Monitor, Rect)>,
}

impl Layout {
    pub fn read(display: &gdk::Display) -> Result<Self> {
        let monitors = display
            .monitors()
            .iter::<gdk::Monitor>()
            .filter_map(|item| item.ok())
            .map(|monitor| {
                let geo = monitor.geometry();
                let rect = Rect {
                    x: geo.x().into(),
                    y: geo.y().into(),
                    w: geo.width().into(),
                    h: geo.height().into(),
                };
                (monitor, rect)
            })
            .filter(|(_, rect)| rect.w > 0. && rect.h > 0.)
            .collect::<Vec<_>>();
        let bounds = monitors
            .iter()
            .map(|(_, rect)| *rect)
            .reduce(Rect::union)
            .context("Wayland не сообщил ни одного активного монитора")?;
        Ok(Self { bounds, monitors })
    }

    pub fn validate(&self, image: Rect) -> Result<()> {
        let expected = self.bounds.w * image.h / self.bounds.h;
        ensure!(
            (image.w - expected).abs() <= 4.0_f64.max(expected * 0.003),
            "Получен снимок {} × {}, а рабочий стол занимает {} × {} логических пикселей (мониторов: {}). В запросе захвата выберите весь экран.",
            image.w,
            image.h,
            self.bounds.w,
            self.bounds.h,
            self.monitors.len()
        );
        Ok(())
    }
}

pub fn open_png(path: &Path) -> Result<ImageSurface> {
    let file =
        fs::File::open(path).with_context(|| format!("Не удалось открыть {}", path.display()))?;
    let mut reader = std::io::BufReader::new(file);
    ImageSurface::create_from_png(&mut reader).context("Не удалось прочитать PNG")
}

fn current_desktop() -> String {
    env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .to_ascii_lowercase()
}

pub fn is_gnome() -> bool {
    current_desktop().split(':').any(|name| name == "gnome")
}

pub fn desktop(bounds: Rect) -> Result<Option<ImageSurface>> {
    let desktop = current_desktop();
    let gnome = is_gnome();
    if gnome && gnome::has_screenshot_permission()? {
        return gnome::capture(bounds).map(Some);
    }
    let wlroots = env::var_os("SWAYSOCK").is_some()
        || env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some()
        || desktop.split(':').any(|name| {
            matches!(
                name,
                "sway" | "hyprland" | "river" | "wayfire" | "labwc" | "niri"
            )
        });
    if wlroots && !gnome {
        match Command::new("grim").arg("-").output() {
            Ok(output) if output.status.success() => {
                return ImageSurface::create_from_png(&mut Cursor::new(output.stdout))
                    .map(Some)
                    .context("grim вернул некорректный PNG");
            }
            Ok(output) => eprintln!("grim: {}", String::from_utf8_lossy(&output.stderr).trim()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => eprintln!("grim: {error}"),
        }
    }
    let started = SystemTime::now();
    let shot = portal_screenshot().context("Запрос к XDG Screenshot Portal")?;
    if gnome && matches!(shot, PortalShot::Rejected) {
        if !request_gnome_permission()? {
            return Ok(None);
        }
        // Let the permission window and GNOME's closing animation leave the scene.
        glib::MainContext::default().block_on(glib::timeout_future(Duration::from_millis(330)));
        if gnome::has_screenshot_permission()? {
            return gnome::capture(bounds).map(Some);
        }
        // Older portals authorize unsandboxed apps without registering a desktop ID.
        let started = SystemTime::now();
        return read_portal_shot(portal_screenshot()?, Some(started));
    }
    read_portal_shot(shot, gnome.then_some(started))
}

enum PortalShot {
    File(String),
    Cancelled,
    Rejected,
}

fn request_gnome_permission() -> Result<bool> {
    let window = gtk::Window::builder()
        .title("MaxShot")
        .resizable(false)
        .build();
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(14)
        .margin_top(22)
        .margin_bottom(22)
        .margin_start(24)
        .margin_end(24)
        .build();
    let label = gtk::Label::builder()
        .label("Разрешите MaxShot делать снимки в диалоге GNOME. При первом разрешении GNOME может показать вспышку.")
        .wrap(true)
        .max_width_chars(40)
        .xalign(0.)
        .build();
    let button = gtk::Button::with_label("Запросить разрешение");
    button.add_css_class("suggested-action");
    content.append(&label);
    content.append(&button);
    window.set_child(Some(&content));
    let loop_ = glib::MainLoop::new(None, false);
    let accepted = Rc::new(std::cell::Cell::new(false));
    button.connect_clicked({
        let loop_ = loop_.clone();
        let accepted = accepted.clone();
        move |button| {
            accepted.set(true);
            button.set_sensitive(false);
            loop_.quit();
        }
    });
    window.connect_close_request({
        let loop_ = loop_.clone();
        move |_| {
            loop_.quit();
            glib::Propagation::Stop
        }
    });
    window.present();
    loop_.run();
    let granted = if accepted.get() {
        let started = SystemTime::now();
        portal_screenshot()
            .and_then(|shot| read_portal_shot(shot, Some(started)))
            .map(|image| image.is_some())
    } else {
        Ok(false)
    };
    window.destroy();
    granted
}

fn read_portal_shot(
    shot: PortalShot,
    gnome_intermediate_started: Option<SystemTime>,
) -> Result<Option<ImageSurface>> {
    let uri = match shot {
        PortalShot::File(uri) => uri,
        PortalShot::Cancelled => return Ok(None),
        PortalShot::Rejected => bail!(
            "Портал не разрешил захват или не смог снять экран. Проверьте разрешение на снимки в настройках конфиденциальности GNOME."
        ),
    };
    let (path, host) = glib::filename_from_uri(&uri).context("Портал вернул некорректный URI")?;
    ensure!(host.is_none(), "Портал вернул нелокальный файл снимка");
    let result = open_png(&path);
    if result.is_ok() {
        if let Some(started) = gnome_intermediate_started {
            remove_gnome_intermediate(&path, started);
        }
    }
    result.map(Some)
}

// GNOME 50's non-interactive portal produces a new Screenshot[-N].png in Pictures.
fn remove_gnome_intermediate(path: &Path, started: SystemTime) {
    let pictures = glib::user_special_dir(glib::UserDirectory::Pictures).filter(|dir| dir.is_dir());
    let destination = pictures.unwrap_or_else(glib::home_dir);
    let known_name = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .is_some_and(|stem| {
            stem == "Screenshot"
                || stem.strip_prefix("Screenshot-").is_some_and(|index| {
                    !index.is_empty() && index.bytes().all(|c| c.is_ascii_digit())
                })
        });
    if path.parent() == Some(destination.as_path())
        && known_name
        && path.extension().is_some_and(|ext| ext == "png")
        && fs::symlink_metadata(path)
            .is_ok_and(|info| info.is_file() && info.modified().is_ok_and(|when| when >= started))
    {
        if let Err(error) = fs::remove_file(path) {
            eprintln!(
                "Не удалось убрать промежуточный снимок {}: {error}",
                path.display()
            );
        }
    }
}

fn new_session_bus() -> Result<gio::DBusConnection, glib::Error> {
    let address =
        gio::dbus_address_get_for_bus_sync(gio::BusType::Session, gio::Cancellable::NONE)?;
    gio::DBusConnection::for_address_sync(
        &address,
        gio::DBusConnectionFlags::AUTHENTICATION_CLIENT
            | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
        None,
        gio::Cancellable::NONE,
    )
}

fn portal_screenshot() -> Result<PortalShot> {
    const DESTINATION: &str = "org.freedesktop.portal.Desktop";
    const OBJECT: &str = "/org/freedesktop/portal/desktop";
    const REQUEST: &str = "org.freedesktop.portal.Request";
    type Values = HashMap<String, glib::Variant>;

    let bus = new_session_bus()?;
    // Registration gives the installed launcher its own permission in the portal.
    if gio::DesktopAppInfo::new(&format!("{APP_ID}.desktop")).is_some() {
        let _ = bus.call_sync(
            Some(DESTINATION),
            OBJECT,
            "org.freedesktop.host.portal.Registry",
            "Register",
            Some(&(APP_ID, Values::new()).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            5_000,
            gio::Cancellable::NONE,
        );
    }
    let sender = bus
        .unique_name()
        .context("D-Bus не присвоил имя соединению")?;
    let token = format!("maxshot_{}", glib::uuid_string_random().replace('-', ""));
    let predicted = format!(
        "/org/freedesktop/portal/desktop/request/{}/{token}",
        sender.trim_start_matches(':').replace('.', "_")
    );
    let response = Rc::new(RefCell::new(None));
    let loop_ = glib::MainLoop::new(None, false);
    let target = Rc::new(RefCell::new(predicted));
    let subscription = bus.subscribe_to_signal(
        Some(DESTINATION),
        Some(REQUEST),
        Some("Response"),
        None,
        None,
        gio::DBusSignalFlags::NONE,
        {
            let response = response.clone();
            let loop_ = loop_.clone();
            let target = target.clone();
            move |signal| {
                if target.borrow().as_str() == signal.object_path {
                    *response.borrow_mut() = Some(signal.parameters.clone());
                    loop_.quit();
                }
            }
        },
    );
    let options: Values = HashMap::from([
        ("handle_token".into(), token.to_variant()),
        ("interactive".into(), false.to_variant()),
    ]);
    let handle = bus.call_sync(
        Some(DESTINATION),
        OBJECT,
        "org.freedesktop.portal.Screenshot",
        "Screenshot",
        Some(&("", options).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        10_000,
        gio::Cancellable::NONE,
    )?;
    let (path,) = handle
        .get::<(glib::variant::ObjectPath,)>()
        .context("Портал вернул некорректный путь запроса")?;
    *target.borrow_mut() = path.to_string();
    if response.borrow().is_none() {
        let timer = glib::timeout_add_local_once(Duration::from_secs(120), {
            let loop_ = loop_.clone();
            move || loop_.quit()
        });
        loop_.run();
        if response.borrow().is_some() {
            timer.remove();
        }
    }
    drop(subscription);
    let Some(response) = response.take() else {
        let _ = bus.call_sync(
            Some(DESTINATION),
            &path,
            REQUEST,
            "Close",
            None,
            None,
            gio::DBusCallFlags::NONE,
            3_000,
            gio::Cancellable::NONE,
        );
        bail!("Портал не ответил за 120 секунд");
    };
    let (code, results) = response
        .get::<(u32, Values)>()
        .context("Некорректный ответ портала")?;
    match code {
        0 => results
            .get("uri")
            .and_then(glib::Variant::get::<String>)
            .map(PortalShot::File)
            .context("Портал не вернул файл снимка"),
        1 => Ok(PortalShot::Cancelled),
        _ => Ok(PortalShot::Rejected),
    }
}
