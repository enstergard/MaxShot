use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::{Rc, Weak},
};

use anyhow::{Context, Result};
use gtk::{gdk, gio, glib, prelude::*};

use crate::{
    capture::Layout,
    document::{COLORS, CanvasPointer, Document, Tool},
    geometry::{Point, Rect, View},
};

struct Editor {
    doc: RefCell<Document>,
    views: RefCell<Vec<EditorView>>,
    cursors: HashMap<Tool, gdk::Cursor>,
    rotation_cursor: gdk::Cursor,
    grab_cursor: gdk::Cursor,
    grabbing_cursor: gdk::Cursor,
    loop_: glib::MainLoop,
    clipboard_owner: Cell<bool>,
    saving: Cell<bool>,
}

struct EditorView {
    window: gtk::Window,
    canvas: gtk::DrawingArea,
    screen: Option<Screen>,
    pointer: Rc<Cell<Option<Point>>>,
    hint: gtk::Label,
    bar: gtk::Box,
    tools: Vec<(Tool, gtk::Button)>,
    colors: Vec<gtk::Button>,
    width: gtk::SpinButton,
    undo: gtk::Button,
    redo: gtk::Button,
    copy: gtk::Button,
    save: gtk::Button,
    text: gtk::Popover,
}

#[derive(Clone, Copy)]
struct Screen {
    desktop: Rect,
    monitor: Rect,
}

const TOOLS: [(Tool, &str, &str); 6] = [
    (Tool::Select, "⌗", "Область · S"),
    (Tool::Arrow, "", "Стрелка · A"),
    (Tool::Pen, "", "Карандаш · P"),
    (Tool::Rectangle, "□", "Прямоугольник · R"),
    (Tool::Marker, "▰", "Маркер · M"),
    (Tool::Text, "T", "Текст · T"),
];

const CSS: &str = "
.maxshot-bar, .maxshot-hint {
  background: #171d29; color: #f3f6fb;
  border: 1px solid #3b465b; border-radius: 14px;
  box-shadow: 0 4px 18px alpha(black, .32);
}
.maxshot-bar { padding: 6px; }
.maxshot-hint { padding: 8px 14px; font-size: 13px; }
.maxshot-bar button { min-width: 24px; min-height: 28px; padding: 2px 6px;
  background: transparent; color: #f3f6fb; border: 1px solid transparent; border-radius: 8px;
  box-shadow: none; }
.maxshot-bar button:hover { background: #303b50; }
.maxshot-bar button:disabled { color: #748198; }
.maxshot-bar .current { background: #274c5b; border-color: #69d6e8; }
.maxshot-bar .tool { font-size: 19px; font-weight: bold; }
.maxshot-bar .swatch { min-width: 18px; min-height: 24px; padding: 2px 3px; }
.maxshot-bar separator { background: #3b465b; margin: 4px; }
.maxshot-bar button.copy:active { color: #748198; }
";

pub fn run(doc: Document, layout: Option<Layout>, display: &gdk::Display) -> Result<()> {
    let css = gtk::CssProvider::new();
    css.load_from_data(CSS);
    gtk::style_context_add_provider_for_display(
        display,
        &css,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    let toolbar_arrow = toolbar_arrow_texture()?;
    let pencil = pencil_texture()?;
    let cursors: HashMap<Tool, gdk::Cursor> = TOOLS
        .into_iter()
        .map(|(tool, _, _)| Ok((tool, tool_cursor(tool, &pencil)?)))
        .collect::<Result<_>>()?;
    let grab_cursor = gdk::Cursor::from_name("grab", cursors.get(&Tool::Text))
        .context("Не удалось создать курсор открытой руки")?;
    let grabbing_cursor = gdk::Cursor::from_name("grabbing", Some(&grab_cursor))
        .context("Не удалось создать курсор перетаскивания")?;
    let editor = Rc::new(Editor {
        doc: RefCell::new(doc),
        views: RefCell::new(Vec::new()),
        cursors,
        rotation_cursor: rotation_cursor()?,
        grab_cursor,
        grabbing_cursor,
        loop_: glib::MainLoop::new(None, false),
        clipboard_owner: Cell::new(false),
        saving: Cell::new(false),
    });
    if let Some(layout) = layout {
        for (monitor, geometry) in layout.monitors {
            let screen = Screen {
                desktop: layout.bounds,
                monitor: geometry,
            };
            let view = editor.make_view(Some(screen), &toolbar_arrow, &pencil);
            view.window.fullscreen_on_monitor(&monitor);
            let weak = Rc::downgrade(&editor);
            monitor.connect_notify_local(Some("geometry"), move |_, _| {
                if let Some(editor) = weak.upgrade() {
                    editor.loop_.quit();
                }
            });
            editor.views.borrow_mut().push(view);
        }
        let weak = Rc::downgrade(&editor);
        display.monitors().connect_items_changed(move |_, _, _, _| {
            if let Some(editor) = weak.upgrade() {
                editor.loop_.quit();
            }
        });
    } else {
        let view = editor.make_view(None, &toolbar_arrow, &pencil);
        view.window.set_default_size(1120, 720);
        editor.views.borrow_mut().push(view);
    }
    editor.refresh();
    for view in editor.views.borrow().iter() {
        view.window.present();
        view.canvas.grab_focus();
    }
    editor.loop_.run();
    for view in editor.views.take() {
        view.text.unparent();
        view.window.destroy();
    }
    let copied = editor.clipboard_owner.get();
    drop(editor);
    if copied {
        keep_clipboard(&display.clipboard());
    }
    Ok(())
}

impl Editor {
    fn make_view(
        self: &Rc<Self>,
        screen: Option<Screen>,
        toolbar_arrow: &gdk::Texture,
        pencil: &gdk::Texture,
    ) -> EditorView {
        let window = gtk::Window::builder()
            .title("MaxShot")
            .decorated(screen.is_none())
            .build();
        let canvas = gtk::DrawingArea::builder()
            .focusable(true)
            .hexpand(true)
            .vexpand(true)
            .build();
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&canvas));
        window.set_child(Some(&overlay));
        let hint = gtk::Label::builder()
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Start)
            .margin_top(18)
            .can_target(false)
            .css_classes(["maxshot-hint"])
            .build();
        overlay.add_overlay(&hint);
        let bar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(2)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::End)
            .margin_bottom(18)
            .css_classes(["maxshot-bar"])
            .build();
        overlay.add_overlay(&bar);

        let mut tools = Vec::new();
        for (tool, icon, name) in TOOLS {
            let button = button(&bar, icon, name);
            button.add_css_class("tool");
            let texture = match tool {
                Tool::Arrow => Some(toolbar_arrow),
                Tool::Pen => Some(pencil),
                _ => None,
            };
            if let Some(texture) = texture {
                let image = gtk::Image::from_paintable(Some(texture));
                image.set_pixel_size(TOOL_ICON_SIZE);
                button.set_child(Some(&image));
            }
            self.action(&button, move |editor, _| editor.select_tool(tool));
            tools.push((tool, button));
        }
        let all = if screen.is_some() {
            button(&bar, "Все экраны", "Выделить все мониторы · Ctrl+A")
        } else {
            icon_button(
                &bar,
                "view-fullscreen-symbolic",
                "Выделить весь снимок · Ctrl+A",
            )
        };
        self.action(&all, |editor, _| editor.select_all());
        separator(&bar);
        let mut colors = Vec::new();
        let names = ["Красный", "Жёлтый", "Зелёный", "Синий", "Белый", "Чёрный"];
        for (id, (r, g, b)) in COLORS.into_iter().enumerate() {
            let item = button(&bar, "", names[id]);
            let dot = gtk::DrawingArea::builder()
                .content_width(18)
                .content_height(18)
                .can_target(false)
                .build();
            dot.set_draw_func(move |_, cr, width, height| {
                let center_x = f64::from(width) / 2.;
                let center_y = f64::from(height) / 2.;
                let outlined = r.max(g).max(b) < 0.3;
                if outlined {
                    cr.set_source_rgb(0.71, 0.76, 0.83);
                    cr.arc(center_x, center_y, 7., 0., std::f64::consts::TAU);
                    if let Err(error) = cr.fill() {
                        eprintln!("MaxShot: {error}");
                    }
                }
                cr.set_source_rgb(r, g, b);
                let radius = if outlined { 5.75 } else { 7. };
                cr.arc(center_x, center_y, radius, 0., std::f64::consts::TAU);
                if let Err(error) = cr.fill() {
                    eprintln!("MaxShot: {error}");
                }
            });
            item.set_child(Some(&dot));
            item.add_css_class("swatch");
            self.action(&item, move |editor, _| {
                editor.doc.borrow_mut().color = id;
                editor.refresh();
            });
            colors.push(item);
        }
        let width = gtk::SpinButton::with_range(1., 32., 1.);
        width.set_width_chars(2);
        width.set_tooltip_text(Some("Толщина · колёсико мыши"));
        bar.append(&width);
        let weak = Rc::downgrade(self);
        width.connect_value_changed(move |field| {
            if let Some(editor) = weak.upgrade() {
                let changed = editor.doc.borrow().width != field.value();
                if changed {
                    editor.doc.borrow_mut().width = field.value();
                    editor.refresh();
                }
            }
        });
        separator(&bar);
        let undo = icon_button(&bar, "edit-undo-symbolic", "Отменить · Ctrl+Z");
        self.action(&undo, |editor, _| editor.history(false));
        let redo = icon_button(&bar, "edit-redo-symbolic", "Повторить · Ctrl+Shift+Z");
        self.action(&redo, |editor, _| editor.history(true));
        let copy = icon_button(
            &bar,
            "edit-copy-symbolic",
            "Копировать снимок · Ctrl+C / Enter",
        );
        copy.add_css_class("copy");
        self.action(&copy, |editor, window| editor.copy(window));
        let save = icon_button(&bar, "document-save-symbolic", "Сохранить PNG · Ctrl+S");
        self.action(&save, |editor, window| editor.save(window));
        let close = icon_button(&bar, "window-close-symbolic", "Закрыть · Esc");
        self.action(&close, |editor, _| editor.loop_.quit());

        let input = gtk::Entry::builder()
            .placeholder_text("Текст пометки · Enter")
            .max_length(240)
            .width_chars(24)
            .build();
        let text = gtk::Popover::builder()
            .child(&input)
            .has_arrow(true)
            .build();
        text.set_parent(&canvas);
        text.connect_closed({
            let weak = Rc::downgrade(self);
            let canvas = canvas.downgrade();
            move |_| {
                if let Some(editor) = weak.upgrade() {
                    editor.doc.borrow_mut().cancel_text_input();
                    editor.redraw();
                }
                if let Some(canvas) = canvas.upgrade() {
                    canvas.grab_focus();
                }
            }
        });
        input.connect_activate({
            let weak = Rc::downgrade(self);
            let text = text.downgrade();
            let window = window.downgrade();
            move |entry| {
                if let Some(editor) = weak.upgrade() {
                    let result = editor.doc.borrow_mut().add_text(&entry.text());
                    if let (Err(error), Some(window)) = (result, window.upgrade()) {
                        show_error(&window, "Не удалось добавить текст", &error);
                    }
                    editor.refresh();
                }
                if let Some(text) = text.upgrade() {
                    text.popdown();
                }
            }
        });

        let weak = Rc::downgrade(self);
        canvas.set_draw_func(move |_, cr, w, h| {
            if let Some(editor) = weak.upgrade() {
                let doc = editor.doc.borrow();
                let view = make_view(doc.bounds, screen, w, h);
                if let Err(error) = doc.preview(cr, view) {
                    eprintln!("MaxShot: {error:#}");
                }
            }
        });
        self.attach_drag(&canvas, screen, &text, &input);
        self.attach_right_click_cancel(&window);
        self.attach_right_click_cancel(&text);
        let pointer = Rc::new(Cell::new(None));
        let motion = gtk::EventControllerMotion::new();
        let update_cursor = {
            let weak = Rc::downgrade(self);
            let pointer = pointer.clone();
            move |motion: &gtk::EventControllerMotion, x, y| {
                let position = Point::new(x, y);
                pointer.set(Some(position));
                if let (Some(editor), Some(canvas)) = (weak.upgrade(), motion.widget()) {
                    editor.update_canvas_cursor(&canvas, screen, Some(position));
                }
            }
        };
        motion.connect_enter(update_cursor.clone());
        motion.connect_motion(update_cursor);
        motion.connect_leave({
            let pointer = pointer.clone();
            let weak = Rc::downgrade(self);
            move |motion| {
                pointer.set(None);
                if let (Some(editor), Some(canvas)) = (weak.upgrade(), motion.widget()) {
                    editor.update_canvas_cursor(&canvas, screen, None);
                }
            }
        });
        canvas.add_controller(motion);
        self.attach_keys(&window);
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        let weak = Rc::downgrade(self);
        scroll.connect_scroll(move |_, _, dy| {
            if let Some(editor) = weak.upgrade() {
                let width = editor.doc.borrow().width;
                editor.doc.borrow_mut().width = (width - dy.signum()).clamp(1., 32.);
                editor.refresh();
            }
            glib::Propagation::Stop
        });
        canvas.add_controller(scroll);
        let weak = Rc::downgrade(self);
        window.connect_close_request(move |_| {
            if let Some(editor) = weak.upgrade() {
                editor.loop_.quit();
            }
            glib::Propagation::Stop
        });
        EditorView {
            window,
            canvas,
            screen,
            pointer,
            hint,
            bar,
            tools,
            colors,
            width,
            undo,
            redo,
            copy,
            save,
            text,
        }
    }

    fn attach_right_click_cancel(self: &Rc<Self>, widget: &impl IsA<gtk::Widget>) {
        let cancel = gtk::EventControllerLegacy::builder()
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        let weak = Rc::downgrade(self);
        cancel.connect_event(move |_, event| {
            if event.event_type() == gdk::EventType::ButtonPress
                && event
                    .downcast_ref::<gdk::ButtonEvent>()
                    .is_some_and(|button| button.button() == gdk::BUTTON_SECONDARY)
                && let Some(editor) = weak.upgrade()
            {
                editor.loop_.quit();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        widget.add_controller(cancel);
    }

    fn action(
        self: &Rc<Self>,
        button: &gtk::Button,
        action: impl Fn(&Rc<Editor>, &gtk::Window) + 'static,
    ) {
        let weak = Rc::downgrade(self);
        button.connect_clicked(move |button| {
            if let (Some(editor), Some(window)) =
                (weak.upgrade(), button.root().and_downcast::<gtk::Window>())
            {
                action(&editor, &window);
            }
        });
    }

    fn attach_drag(
        self: &Rc<Self>,
        canvas: &gtk::DrawingArea,
        screen: Option<Screen>,
        text: &gtk::Popover,
        input: &gtk::Entry,
    ) {
        let drag = gtk::GestureDrag::builder()
            .button(gdk::BUTTON_PRIMARY)
            .build();
        let start = Rc::new(Cell::new(None::<(View, f64, f64)>));
        drag.connect_drag_begin({
            let weak = Rc::downgrade(self);
            let start = start.clone();
            move |gesture, x, y| {
                let (Some(editor), Some(canvas)) = (weak.upgrade(), gesture.widget()) else {
                    return;
                };
                canvas.grab_focus();
                let mut doc = editor.doc.borrow_mut();
                let view = make_view(doc.bounds, screen, canvas.width(), canvas.height());
                let point = view.point(x, y);
                let had_selection = doc.selection.is_some();
                let accepted = doc.begin(point);
                let reset_selection = had_selection && doc.selection.is_none();
                drop(doc);
                if accepted {
                    start.set(Some((view, x, y)));
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    editor.update_canvas_cursor(&canvas, screen, Some(Point::new(x, y)));
                    if reset_selection {
                        editor.refresh();
                    } else {
                        editor.redraw();
                    }
                }
            }
        });
        drag.connect_drag_update({
            let weak = Rc::downgrade(self);
            let start = start.clone();
            move |_, dx, dy| {
                if let (Some(editor), Some((view, x, y))) = (weak.upgrade(), start.get()) {
                    editor.doc.borrow_mut().update(view.point(x + dx, y + dy));
                    editor.redraw();
                }
            }
        });
        drag.connect_drag_end({
            let weak = Rc::downgrade(self);
            let start = start.clone();
            let text = text.downgrade();
            let input = input.downgrade();
            move |_, dx, dy| {
                let (Some(editor), Some((view, x, y))) = (weak.upgrade(), start.take()) else {
                    return;
                };
                let ask_for_text = editor.doc.borrow_mut().finish(view.point(x + dx, y + dy));
                if ask_for_text {
                    if let (Some(text), Some(input)) = (text.upgrade(), input.upgrade()) {
                        input.set_text("");
                        text.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
                        text.popup();
                        input.grab_focus();
                    } else {
                        editor.doc.borrow_mut().cancel_text_input();
                    }
                }
                editor.refresh();
            }
        });
        let weak = Rc::downgrade(self);
        drag.connect_cancel(move |_, _| {
            if let (Some(_), Some(editor)) = (start.take(), weak.upgrade()) {
                editor.doc.borrow_mut().cancel_drag();
                editor.refresh();
            }
        });
        canvas.add_controller(drag);
    }

    fn attach_keys(self: &Rc<Self>, window: &gtk::Window) {
        let keys = gtk::EventControllerKey::new();
        let weak: Weak<Self> = Rc::downgrade(self);
        keys.connect_key_pressed(move |control, key, _, mods| {
            let (Some(editor), Some(window)) = (
                weak.upgrade(),
                control.widget().and_downcast::<gtk::Window>(),
            ) else {
                return glib::Propagation::Proceed;
            };
            let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
            let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
            if let Some(focus) = gtk::prelude::GtkWindowExt::focus(&window) {
                if focus.is::<gtk::Text>()
                    || focus.is::<gtk::Entry>()
                    || focus.is::<gtk::SpinButton>()
                {
                    if key == gdk::Key::Escape {
                        if let Some(popover) = focus
                            .ancestor(gtk::Popover::static_type())
                            .and_downcast::<gtk::Popover>()
                        {
                            popover.popdown();
                        } else {
                            editor.loop_.quit();
                        }
                        return glib::Propagation::Stop;
                    }
                    return glib::Propagation::Proceed;
                }
            }
            let ch = key
                .to_unicode()
                .and_then(|letter| letter.to_lowercase().next());
            match (ctrl, ch, key) {
                (_, _, gdk::Key::Escape) => editor.loop_.quit(),
                (true, Some('c' | 'с'), _) | (false, _, gdk::Key::Return | gdk::Key::KP_Enter) => {
                    editor.copy(&window)
                }
                (true, Some('s' | 'ы'), _) => editor.save(&window),
                (true, Some('z' | 'я'), _) => editor.history(shift),
                (true, Some('y' | 'н'), _) => editor.history(true),
                (true, Some('a' | 'ф'), _) => editor.select_all(),
                (false, _, gdk::Key::BackSpace | gdk::Key::Delete) => {
                    let deleted = editor.doc.borrow_mut().delete_selected_text();
                    if !deleted {
                        return glib::Propagation::Proceed;
                    }
                    editor.refresh();
                }
                (false, Some('s' | 'ы'), _) => editor.select_tool(Tool::Select),
                (false, Some('a' | 'ф'), _) => editor.select_tool(Tool::Arrow),
                (false, Some('p' | 'з'), _) => editor.select_tool(Tool::Pen),
                (false, Some('r' | 'к'), _) => editor.select_tool(Tool::Rectangle),
                (false, Some('m' | 'ь'), _) => editor.select_tool(Tool::Marker),
                (false, Some('t' | 'е'), _) => editor.select_tool(Tool::Text),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        window.add_controller(keys);
    }

    fn select_tool(&self, tool: Tool) {
        self.doc.borrow_mut().select_tool(tool);
        if tool != Tool::Text {
            self.close_text_input();
        }
        self.refresh();
    }

    fn select_all(&self) {
        self.doc.borrow_mut().select_all();
        self.close_text_input();
        self.refresh();
    }

    fn close_text_input(&self) {
        for view in self.views.borrow().iter() {
            if view.text.is_visible() {
                view.text.popdown();
            }
        }
    }

    fn history(&self, redo: bool) {
        let mut doc = self.doc.borrow_mut();
        if redo {
            doc.redo();
        } else {
            doc.undo();
        }
        drop(doc);
        self.refresh();
    }

    fn redraw(&self) {
        for view in self.views.borrow().iter() {
            view.canvas.queue_draw();
        }
    }

    fn update_canvas_cursor(
        &self,
        canvas: &impl IsA<gtk::Widget>,
        screen: Option<Screen>,
        pointer: Option<Point>,
    ) {
        let doc = self.doc.borrow();
        let position = pointer.map(|point| {
            make_view(doc.bounds, screen, canvas.width(), canvas.height()).point(point.x, point.y)
        });
        let cursor = match doc.canvas_pointer(position) {
            CanvasPointer::Rotate => Some(&self.rotation_cursor),
            CanvasPointer::Grab => Some(&self.grab_cursor),
            CanvasPointer::Grabbing => Some(&self.grabbing_cursor),
            CanvasPointer::Default => self.cursors.get(&doc.tool),
        };
        if canvas.cursor().as_ref() != cursor {
            canvas.set_cursor(cursor);
        }
    }

    fn refresh(&self) {
        let (tool, selected, color, width, can_undo, can_redo) = {
            let doc = self.doc.borrow();
            (
                doc.tool,
                doc.selection,
                doc.color,
                doc.width,
                doc.can_undo(),
                doc.can_redo(),
            )
        };
        let show_tools = selected.is_some();
        for view in self.views.borrow().iter() {
            self.update_canvas_cursor(&view.canvas, view.screen, view.pointer.get());
            view.canvas.queue_draw();
            view.bar.set_visible(show_tools);
            view.hint.set_visible(show_tools);
            if let Some(rect) = selected {
                let hint = if tool == Tool::Text {
                    format!(
                        "{} × {} px · Нарисуйте рамку, перетащите текст или потяните за круг поворота",
                        rect.w, rect.h
                    )
                } else {
                    format!("{} × {} px", rect.w, rect.h)
                };
                view.hint.set_label(&hint);
            }
            for (id, button) in &view.tools {
                current(button, *id == tool);
                button.set_sensitive(*id == Tool::Select || selected.is_some());
            }
            for (id, button) in view.colors.iter().enumerate() {
                current(button, id == color);
            }
            if view.width.value() != width {
                view.width.set_value(width);
            }
            view.copy.set_sensitive(selected.is_some());
            view.save
                .set_sensitive(selected.is_some() && !self.saving.get());
            view.undo.set_sensitive(can_undo);
            view.redo.set_sensitive(can_redo);
        }
    }

    fn copy(&self, window: &gtk::Window) {
        if self.doc.borrow().selection.is_none() {
            return;
        }
        for view in self.views.borrow().iter() {
            view.copy.set_sensitive(false);
        }
        let result = (|| -> Result<()> {
            let png = self.doc.borrow().png()?;
            let provider =
                gdk::ContentProvider::for_bytes("image/png", &glib::Bytes::from_owned(png));
            gtk::prelude::WidgetExt::display(window)
                .clipboard()
                .set_content(Some(&provider))?;
            Ok(())
        })();
        match result {
            Ok(()) => {
                self.clipboard_owner.set(true);
                self.loop_.quit();
            }
            Err(error) => {
                self.refresh();
                show_error(window, "Не удалось скопировать снимок", &error);
            }
        }
    }

    fn save(self: &Rc<Self>, window: &gtk::Window) {
        if self.doc.borrow().selection.is_none() || self.saving.replace(true) {
            return;
        }
        let png = match self.doc.borrow().png() {
            Ok(png) => png,
            Err(error) => {
                self.saving.set(false);
                show_error(window, "Не удалось подготовить снимок", &error);
                return;
            }
        };
        self.refresh();
        let dialog = gtk::FileDialog::builder()
            .title("Сохранить снимок как PNG")
            .modal(true)
            .initial_name(format!(
                "MaxShot-{}.png",
                glib::DateTime::now_local()
                    .and_then(|now| now.format("%Y-%m-%d_%H-%M-%S"))
                    .unwrap_or_else(|_| "screenshot".into())
            ))
            .build();
        if let Some(folder) =
            glib::user_special_dir(glib::UserDirectory::Pictures).filter(|dir| dir.is_dir())
        {
            dialog.set_initial_folder(Some(&gio::File::for_path(folder)));
        }
        let weak = Rc::downgrade(self);
        let parent = window.downgrade();
        dialog.save(Some(window), gio::Cancellable::NONE, move |result| {
            let (Some(editor), Some(window)) = (weak.upgrade(), parent.upgrade()) else {
                return;
            };
            editor.saving.set(false);
            editor.refresh();
            match result {
                Ok(file) => match file.replace_contents(
                    &png,
                    None,
                    false,
                    gio::FileCreateFlags::PRIVATE,
                    gio::Cancellable::NONE,
                ) {
                    Ok(_) => editor.loop_.quit(),
                    Err(error) => show_error(&window, "Не удалось сохранить снимок", &error.into()),
                },
                Err(error)
                    if !error.matches(gtk::DialogError::Dismissed)
                        && !error.matches(gtk::DialogError::Cancelled) =>
                {
                    show_error(&window, "Не удалось открыть окно сохранения", &error.into());
                }
                Err(_) => {}
            }
        });
    }
}

const TOOL_ICON_SIZE: i32 = 19;
const PENCIL_TIP: (i32, i32) = (3, 15);

fn toolbar_arrow_texture() -> Result<gdk::Texture> {
    let surface =
        cairo::ImageSurface::create(cairo::Format::ARgb32, TOOL_ICON_SIZE, TOOL_ICON_SIZE)?;
    let cr = cairo::Context::new(&surface)?;
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_join(cairo::LineJoin::Round);
    cr.set_source_rgb(0.95, 0.96, 0.98);
    cr.set_line_width(1.8);
    cr.move_to(3.8, 14.4);
    cr.line_to(14.4, 3.8);
    cr.move_to(8.7, 3.8);
    cr.line_to(14.4, 3.8);
    cr.line_to(14.4, 9.5);
    cr.stroke()?;
    texture_from_surface(&surface)
}

fn pencil_texture() -> Result<gdk::Texture> {
    let surface =
        cairo::ImageSurface::create(cairo::Format::ARgb32, TOOL_ICON_SIZE, TOOL_ICON_SIZE)?;
    let cr = cairo::Context::new(&surface)?;
    let (tip_x, tip_y) = (f64::from(PENCIL_TIP.0), f64::from(PENCIL_TIP.1));
    cr.set_line_join(cairo::LineJoin::Round);
    cr.move_to(tip_x, tip_y);
    cr.line_to(4.2, 10.8);
    cr.line_to(11.8, 3.2);
    cr.line_to(14.8, 6.2);
    cr.line_to(7.2, 13.8);
    cr.close_path();
    cr.set_source_rgb(0.10, 0.13, 0.19);
    cr.set_line_width(2.);
    cr.stroke_preserve()?;
    cr.set_source_rgb(0.97, 0.98, 0.99);
    cr.fill()?;

    cr.move_to(tip_x, tip_y);
    cr.line_to(4.2, 10.8);
    cr.line_to(7.2, 13.8);
    cr.close_path();
    cr.set_source_rgb(0.84, 0.86, 0.89);
    cr.fill()?;
    cr.move_to(tip_x, tip_y);
    cr.line_to(3.5, 13.3);
    cr.line_to(4.7, 14.5);
    cr.close_path();
    cr.set_source_rgb(0.22, 0.28, 0.36);
    cr.fill()?;

    cr.set_source_rgb(0.38, 0.42, 0.49);
    cr.set_line_width(0.65);
    cr.move_to(10.9, 4.1);
    cr.line_to(13.9, 7.1);
    cr.move_to(9.8, 5.2);
    cr.line_to(12.8, 8.2);
    cr.move_to(5.5, 11.6);
    cr.line_to(10.4, 6.7);
    cr.stroke()?;

    texture_from_surface(&surface)
}

fn tool_cursor(tool: Tool, pencil: &gdk::Texture) -> Result<gdk::Cursor> {
    let (paths, hotspot, solid): (&[&[(f64, f64)]], _, _) = match tool {
        Tool::Select => (
            &[
                &[(9.5, 2.5), (9.5, 6.5)],
                &[(9.5, 12.5), (9.5, 16.5)],
                &[(2.5, 9.5), (6.5, 9.5)],
                &[(12.5, 9.5), (16.5, 9.5)],
            ],
            (9, 9),
            false,
        ),
        Tool::Text => (
            &[
                &[(6.5, 3.5), (11.5, 3.5)],
                &[(9.5, 3.5), (9.5, 14.5)],
                &[(6.5, 14.5), (11.5, 14.5)],
            ],
            (9, 9),
            false,
        ),
        Tool::Arrow => (
            &[
                &[(3.5, 10.5), (3.5, 3.5), (10.5, 3.5)],
                &[(3.5, 3.5), (15.5, 15.5)],
            ],
            (3, 3),
            false,
        ),
        Tool::Pen => {
            return Ok(gdk::Cursor::from_texture(
                pencil,
                PENCIL_TIP.0,
                PENCIL_TIP.1,
                None,
            ));
        }
        Tool::Rectangle => (
            &[&[(3.5, 4.5), (15.5, 4.5), (15.5, 14.5), (3.5, 14.5)]],
            (3, 4),
            false,
        ),
        Tool::Marker => (
            &[&[
                (4., 15.),
                (3.8, 11.6),
                (6., 9.4),
                (7., 9.4),
                (12.2, 4.2),
                (15.8, 7.8),
                (10.6, 13.),
                (10.6, 14.),
                (8.8, 15.8),
            ]],
            (4, 15),
            true,
        ),
    };

    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 19, 19)?;
    let cr = cairo::Context::new(&surface)?;
    cr.set_line_join(cairo::LineJoin::Round);
    cr.set_line_cap(cairo::LineCap::Round);
    for path in paths {
        cr.move_to(path[0].0, path[0].1);
        for &(x, y) in &path[1..] {
            cr.line_to(x, y);
        }
        if solid || tool == Tool::Rectangle {
            cr.close_path();
        }
    }
    cr.set_source_rgb(0.08, 0.11, 0.16);
    cr.set_line_width(match tool {
        Tool::Select => 3.6,
        _ if solid => 2.2,
        _ => 2.7,
    });
    cr.stroke_preserve()?;
    if tool == Tool::Marker {
        cr.set_source_rgb(0.99, 0.84, 0.51);
    } else {
        cr.set_source_rgb(0.96, 0.98, 1.);
    }
    if solid {
        cr.fill()?;
    } else {
        cr.set_line_width(if tool == Tool::Select { 1.8 } else { 1.15 });
        cr.stroke()?;
    }
    if tool == Tool::Marker {
        cr.set_source_rgba(0.08, 0.11, 0.16, 0.8);
        cr.set_line_width(1.);
        cr.move_to(6., 9.8);
        cr.line_to(9.9, 13.7);
        cr.stroke()?;
    }

    cursor_from_surface(&surface, hotspot)
}

fn rotation_cursor() -> Result<gdk::Cursor> {
    use std::f64::consts::{FRAC_PI_2, PI};

    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 19, 19)?;
    let cr = cairo::Context::new(&surface)?;
    cr.set_line_join(cairo::LineJoin::Round);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.arc(9.5, 9.5, 5.8, -FRAC_PI_2, PI);
    cr.move_to(1.7, 12.5);
    cr.line_to(3.7, 9.5);
    cr.line_to(6.6, 12.1);
    cr.set_source_rgb(0.08, 0.11, 0.16);
    cr.set_line_width(3.4);
    cr.stroke_preserve()?;
    cr.set_source_rgb(0.96, 0.98, 1.);
    cr.set_line_width(1.55);
    cr.stroke()?;
    cursor_from_surface(&surface, (9, 9))
}

fn cursor_from_surface(surface: &cairo::ImageSurface, (x, y): (i32, i32)) -> Result<gdk::Cursor> {
    Ok(gdk::Cursor::from_texture(
        &texture_from_surface(surface)?,
        x,
        y,
        None,
    ))
}

fn texture_from_surface(surface: &cairo::ImageSurface) -> Result<gdk::Texture> {
    let mut png = Vec::new();
    surface.write_to_png(&mut png)?;
    Ok(gdk::Texture::from_bytes(&glib::Bytes::from_owned(png))?)
}

fn make_view(image: Rect, screen: Option<Screen>, width: i32, height: i32) -> View {
    let widget = Rect::from_size(width.max(1).into(), height.max(1).into());
    match screen {
        Some(screen) => View::monitor(screen.desktop, screen.monitor, image, widget),
        None => View::fit(image, widget),
    }
}

fn button(bar: &gtk::Box, label: &str, tip: &str) -> gtk::Button {
    let button = gtk::Button::with_label(label);
    add_button(bar, &button, tip);
    button
}

fn icon_button(bar: &gtk::Box, icon: &str, tip: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    add_button(bar, &button, tip);
    button
}

fn add_button(bar: &gtk::Box, button: &gtk::Button, tip: &str) {
    button.set_tooltip_text(Some(tip));
    button.set_focus_on_click(false);
    button.update_property(&[gtk::accessible::Property::Label(tip)]);
    bar.append(button);
}

fn separator(bar: &gtk::Box) {
    bar.append(&gtk::Separator::new(gtk::Orientation::Vertical));
}

fn current(button: &gtk::Button, selected: bool) {
    if selected {
        button.add_css_class("current");
    } else {
        button.remove_css_class("current");
    }
}

fn show_error(window: &gtk::Window, message: &str, error: &anyhow::Error) {
    gtk::AlertDialog::builder()
        .message(message)
        .detail(format!("{error:#}"))
        .buttons(["Закрыть"])
        .build()
        .show(Some(window));
}

fn keep_clipboard(clipboard: &gdk::Clipboard) {
    if !clipboard.is_local() {
        return;
    }
    let loop_ = glib::MainLoop::new(None, false);
    let owner = clipboard.connect_changed({
        let loop_ = loop_.clone();
        move |clipboard| {
            if !clipboard.is_local() {
                loop_.quit();
            }
        }
    });
    clipboard.store_async(glib::Priority::DEFAULT, gio::Cancellable::NONE, {
        let loop_ = loop_.clone();
        move |result| {
            if result.is_ok() {
                loop_.quit();
            }
        }
    });
    // Wayland sessions without persistent clipboard storage keep this process as the data source.
    loop_.run();
    clipboard.disconnect(owner);
}
