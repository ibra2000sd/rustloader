//! Headless GUI checks: the real `RustloaderApp` (its own database, backend
//! actor and download engine) driven through its real widget tree with
//! synthetic mouse and keyboard events, and drawn by iced's software renderer.
//!
//! No window, display or OS permission is needed, so it runs in CI. What it
//! cannot reach: the OS window itself, native dialogs (rfd), and anything
//! that opens another application. Screenshots land in
//! `target/tmp/gui-headless/` for a person to look at.
//!
//! Unix only: the app finds its data folder through `$HOME` (and XDG on
//! Linux), which this test points at a temporary folder. On Windows the data
//! folder comes from the Known Folder API and would be the user's real one.
#![cfg(unix)]

use iced::advanced::graphics::Viewport;
use iced::futures::StreamExt;
use iced::keyboard::{self, key::Named, Key, Location, Modifiers};
use iced::mouse::{self, Cursor};
use iced::{Application, Event, Pixels, Point, Rectangle, Size, Transformation};
use iced_runtime::command::Action;
use iced_runtime::user_interface::{Cache, UserInterface};
use rustloader::gui::{Message, RustloaderApp};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

type Primitive = iced_tiny_skia::Primitive;

/// Logical size of the window `main.rs` opens.
const WINDOW: Size = Size::new(900.0, 600.0);

struct Harness {
    app: RustloaderApp,
    renderer: iced::Renderer,
    cache: Cache,
    cursor: Cursor,
    /// Logical window size; starts as `WINDOW`.
    size: Size,
    rt: tokio::runtime::Runtime,
    tx: mpsc::Sender<Message>,
    rx: mpsc::Receiver<Message>,
    /// Every message the app handled, in order (Debug, shortened).
    seen: Vec<String>,
    shots: PathBuf,
}

impl Harness {
    fn new(shots: PathBuf) -> Self {
        {
            let mut fonts = iced::advanced::graphics::text::font_system()
                .write()
                .expect("font system");
            for font in rustloader::gui::theme::font_bytes() {
                fonts.load_font(font);
            }
        }
        // The update check in the returned command would reach the network.
        let (app, _update_check) = RustloaderApp::new(Vec::new());
        let renderer = iced::Renderer::TinySkia(iced_tiny_skia::Renderer::new(
            iced_tiny_skia::Backend::new(),
            rustloader::gui::theme::FONT_UI,
            Pixels(16.0),
        ));
        let (tx, rx) = mpsc::channel();
        let rt = tokio::runtime::Runtime::new().expect("runtime");
        let harness = Self {
            app,
            renderer,
            cache: Cache::new(),
            cursor: Cursor::Unavailable,
            size: WINDOW,
            rt,
            tx,
            rx,
            seen: Vec::new(),
            shots,
        };
        // Backend events reach the app through its subscription; the default
        // settings enable no other one (clipboard, bridge).
        for recipe in harness.app.subscription().into_recipes() {
            let mut stream = iced::advanced::subscription::Recipe::stream(
                recipe,
                Box::pin(iced::futures::stream::pending()),
            );
            let tx = harness.tx.clone();
            harness.rt.spawn(async move {
                while let Some(message) = stream.next().await {
                    if tx.send(message).is_err() {
                        break;
                    }
                }
            });
        }
        harness
    }

    fn handle(&mut self, message: Message) {
        let mut line = format!("{message:?}");
        line.truncate(600);
        self.seen.push(line);
        let command = self.app.update(message);
        self.run(command);
    }

    fn run(&mut self, command: iced::Command<Message>) {
        for action in command.actions() {
            match action {
                Action::Future(future) => {
                    let tx = self.tx.clone();
                    self.rt.spawn(async move {
                        let _ = tx.send(future.await);
                    });
                }
                Action::Stream(mut stream) => {
                    let tx = self.tx.clone();
                    self.rt.spawn(async move {
                        while let Some(message) = stream.next().await {
                            let _ = tx.send(message);
                        }
                    });
                }
                other => self.seen.push(format!("(not run: {other:?})")),
            }
        }
    }

    /// Feed events to the widget tree, as the window loop does, and handle
    /// the messages the widgets publish.
    fn events(&mut self, events: &[Event]) {
        let cache = std::mem::replace(&mut self.cache, Cache::new());
        let mut ui = UserInterface::build(self.app.view(), self.size, cache, &mut self.renderer);
        let mut messages = Vec::new();
        let _ = ui.update(
            events,
            self.cursor,
            &mut self.renderer,
            &mut iced::advanced::clipboard::Null,
            &mut messages,
        );
        self.cache = ui.into_cache();
        for message in messages {
            self.handle(message);
        }
    }

    /// Handle messages from commands and the backend until none arrives for
    /// `quiet`, or until `limit` has passed.
    fn settle(&mut self, quiet: Duration, limit: Duration) {
        let deadline = Instant::now() + limit;
        while let Ok(message) = self.rx.recv_timeout(quiet) {
            self.handle(message);
            if Instant::now() > deadline {
                break;
            }
        }
    }

    /// Handle messages until `done` holds, or fail after `limit`.
    fn wait_until(&mut self, what: &str, limit: Duration, done: impl Fn(&mut Self) -> bool) {
        let deadline = Instant::now() + limit;
        while !done(self) {
            if Instant::now() > deadline {
                let visible: Vec<_> = self.texts().into_iter().map(|t| t.0).collect();
                panic!(
                    "timed out waiting for {what}; visible text: {visible:?}\nmessages: {:#?}",
                    self.seen
                );
            }
            if let Ok(message) = self.rx.recv_timeout(Duration::from_millis(50)) {
                self.handle(message);
            }
        }
    }

    fn draw(&mut self) {
        use iced::advanced::Renderer as _;
        // The window loop sends this before every frame.
        self.events(&[Event::Window(
            iced::window::Id::MAIN,
            iced::window::Event::RedrawRequested(Instant::now()),
        )]);
        self.renderer.clear();
        let theme = self.app.theme();
        let cache = std::mem::replace(&mut self.cache, Cache::new());
        let mut ui = UserInterface::build(self.app.view(), self.size, cache, &mut self.renderer);
        ui.draw(
            &mut self.renderer,
            &theme,
            &iced::advanced::renderer::Style {
                text_color: theme.palette().text,
            },
            self.cursor,
        );
        self.cache = ui.into_cache();
    }

    fn primitives<T>(
        &mut self,
        f: impl FnOnce(&mut iced_tiny_skia::Backend, &[Primitive]) -> T,
    ) -> T {
        match &mut self.renderer {
            iced::Renderer::TinySkia(renderer) => renderer.with_primitives(f),
            #[allow(unreachable_patterns)]
            _ => unreachable!("the harness builds a tiny-skia renderer"),
        }
    }

    /// Every piece of text drawn: its bounds in window coordinates, and the
    /// layer clipping it (a scrollable's area, or everywhere).
    fn drawn_text(&mut self) -> Vec<DrawnText> {
        self.draw();
        let mut out = Vec::new();
        let unclipped = Rectangle::new(Point::new(-1e6, -1e6), Size::new(2e6, 2e6));
        self.primitives(|_, primitives| {
            for primitive in primitives {
                collect_text(primitive, Transformation::IDENTITY, unclipped, &mut out);
            }
        });
        out
    }

    /// Every piece of text on screen, with its bounds in window coordinates.
    fn texts(&mut self) -> Vec<(String, Rectangle)> {
        self.drawn_text()
            .into_iter()
            .map(|(text, bounds, _)| (text, bounds))
            .collect()
    }

    /// Bounds of every raster image drawn (the app icon, thumbnails), and
    /// how many vector icons are drawn.
    fn pictures(&mut self) -> (Vec<Rectangle>, usize) {
        fn walk(p: &Primitive, at: Transformation, images: &mut Vec<Rectangle>, svgs: &mut usize) {
            match p {
                Primitive::Image { bounds, .. } => images.push(*bounds * at),
                Primitive::Svg { .. } => *svgs += 1,
                Primitive::Group { primitives } => {
                    primitives.iter().for_each(|p| walk(p, at, images, svgs))
                }
                Primitive::Clip { content, .. } => walk(content, at, images, svgs),
                Primitive::Cache { content } => walk(content, at, images, svgs),
                Primitive::Transform {
                    transformation,
                    content,
                } => walk(content, at * *transformation, images, svgs),
                _ => {}
            }
        }
        self.draw();
        let (mut images, mut svgs) = (Vec::new(), 0);
        self.primitives(|_, primitives| {
            for p in primitives {
                walk(p, Transformation::IDENTITY, &mut images, &mut svgs);
            }
        });
        (images, svgs)
    }

    /// The thumbnail on New Download's card: an image covering its 208x117
    /// frame (a 4:3 picture is drawn taller and clipped to it).
    fn thumbnail(&mut self) -> Option<Rectangle> {
        self.pictures()
            .0
            .into_iter()
            .find(|r| r.width >= 207.0 && r.height >= 116.0)
    }

    /// Pairs of texts drawn over each other.
    fn overlapping(&mut self) -> Vec<(String, String)> {
        let window = Rectangle::new(Point::ORIGIN, self.size);
        let visible: Vec<_> = self
            .drawn_text()
            .into_iter()
            .filter_map(|(text, bounds, layer)| {
                let area = layer.intersection(&window)?;
                Some((text, bounds.intersection(&area)?))
            })
            .collect();
        let mut out = Vec::new();
        for (i, (a, at)) in visible.iter().enumerate() {
            for (b, bt) in &visible[i + 1..] {
                if at
                    .intersection(bt)
                    .is_some_and(|o| o.width > 1.0 && o.height > 1.0)
                {
                    out.push((a.clone(), b.clone()));
                }
            }
        }
        out
    }

    /// Text cut off on screen: wider than the layer holding it, or below
    /// the window with no scrollable around it. `scrolls_itself` lists text
    /// that may scroll within its own widget (a text field's value).
    fn overflowing(&mut self, scrolls_itself: &[&str]) -> Vec<(String, Rectangle)> {
        let window = Rectangle::new(Point::ORIGIN, self.size);
        self.drawn_text()
            .into_iter()
            .filter(|(text, bounds, layer)| {
                let Some(area) = layer.intersection(&window) else {
                    return false;
                };
                let Some(visible) = bounds.intersection(&area) else {
                    return false; // scrolled out of view
                };
                let cut_sideways =
                    bounds.x < area.x - 1.0 || bounds.x + bounds.width > area.x + area.width + 1.0;
                let past_bottom = bounds.y + bounds.height > visible.y + visible.height + 1.0
                    && area.y + area.height >= window.height - 1.0;
                (cut_sideways || past_bottom) && !scrolls_itself.contains(&text.as_str())
            })
            .map(|(text, bounds, _)| (text, bounds))
            .collect()
    }

    fn find(&mut self, label: &str) -> Rectangle {
        let texts = self.texts();
        let matches: Vec<_> = texts.iter().filter(|(text, _)| text == label).collect();
        match matches.as_slice() {
            [(_, bounds)] => *bounds,
            _ => panic!(
                "expected one {label:?} on screen, found {}; visible: {:?}",
                matches.len(),
                texts.iter().map(|t| &t.0).collect::<Vec<_>>()
            ),
        }
    }

    /// The text on the same line as `label`, right of it (a slider's value).
    fn value_beside(&mut self, label: &str) -> (String, Rectangle) {
        let at = self.find(label);
        self.texts()
            .into_iter()
            .filter(|(_, b)| (b.y - at.y).abs() < 1.0 && b.x > at.x + at.width)
            .max_by(|a, b| a.1.x.total_cmp(&b.1.x))
            .unwrap_or_else(|| panic!("no value beside {label:?}"))
    }

    /// A text that is exactly `text` (a row title), not one containing it.
    fn shows_exact(&mut self, text: &str) -> bool {
        self.texts().iter().any(|(t, _)| t == text)
    }

    fn shows(&mut self, needle: &str) -> bool {
        self.texts().iter().any(|(text, _)| text.contains(needle))
    }

    fn click_at(&mut self, at: Point) {
        self.cursor = Cursor::Available(at);
        self.events(&[Event::Mouse(mouse::Event::CursorMoved { position: at })]);
        self.events(&[Event::Mouse(mouse::Event::ButtonPressed(
            mouse::Button::Left,
        ))]);
        self.events(&[Event::Mouse(mouse::Event::ButtonReleased(
            mouse::Button::Left,
        ))]);
    }

    /// Click `label` in the row titled `title`: the nearest one below it.
    fn click_in_row(&mut self, title: &str, label: &str) {
        let texts = self.texts();
        let top = texts
            .iter()
            .find(|(t, _)| t == title)
            .unwrap_or_else(|| {
                let visible: Vec<_> = texts.iter().map(|t| &t.0).collect();
                panic!("no row {title:?}; visible: {visible:?}")
            })
            .1;
        let target = texts
            .iter()
            .filter(|(t, b)| t == label && b.y > top.y)
            .min_by(|a, b| a.1.y.total_cmp(&b.1.y))
            .unwrap_or_else(|| panic!("no {label:?} under {title:?}"))
            .1;
        self.click_at(target.center());
    }

    /// Click the one text that starts with `prefix` (a label with a count).
    fn click_prefix(&mut self, prefix: &str) {
        let texts = self.texts();
        let matches: Vec<_> = texts
            .iter()
            .filter(|(t, _)| t.starts_with(prefix))
            .collect();
        match matches.as_slice() {
            [(_, bounds)] => self.click_at(bounds.center()),
            _ => panic!(
                "expected one text starting {prefix:?}, found {}",
                matches.len()
            ),
        }
    }

    fn click(&mut self, label: &str) {
        let bounds = self.find(label);
        self.click_at(bounds.center());
    }

    /// Press at `from`, move to `to` in steps, release there.
    fn drag(&mut self, from: Point, to: Point) {
        self.cursor = Cursor::Available(from);
        self.events(&[Event::Mouse(mouse::Event::CursorMoved { position: from })]);
        self.events(&[Event::Mouse(mouse::Event::ButtonPressed(
            mouse::Button::Left,
        ))]);
        for step in 1..=8 {
            let t = step as f32 / 8.0;
            let at = Point::new(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t);
            self.cursor = Cursor::Available(at);
            self.events(&[Event::Mouse(mouse::Event::CursorMoved { position: at })]);
        }
        self.events(&[Event::Mouse(mouse::Event::ButtonReleased(
            mouse::Button::Left,
        ))]);
    }

    fn scroll_down(&mut self, at: Point) {
        self.cursor = Cursor::Available(at);
        self.events(&[Event::Mouse(mouse::Event::CursorMoved { position: at })]);
        self.events(&[Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Lines { x: 0.0, y: -50.0 },
        })]);
    }

    fn scroll_up(&mut self, at: Point) {
        self.cursor = Cursor::Available(at);
        self.events(&[Event::Mouse(mouse::Event::CursorMoved { position: at })]);
        self.events(&[Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Lines { x: 0.0, y: 50.0 },
        })]);
    }

    fn key(&mut self, key: Key, text: Option<&str>) {
        self.events(&[Event::Keyboard(keyboard::Event::KeyPressed {
            key: key.clone(),
            location: Location::Standard,
            modifiers: Modifiers::default(),
            text: text.map(Into::into),
        })]);
        self.events(&[Event::Keyboard(keyboard::Event::KeyReleased {
            key,
            location: Location::Standard,
            modifiers: Modifiers::default(),
        })]);
    }

    fn type_text(&mut self, text: &str) {
        for c in text.chars() {
            let s = c.to_string();
            self.key(Key::Character(s.as_str().into()), Some(&s));
        }
    }

    fn select_all_and_delete(&mut self) {
        let command = if cfg!(target_os = "macos") {
            Modifiers::LOGO
        } else {
            Modifiers::CTRL
        };
        // Text inputs read modifiers from ModifiersChanged, as winit sends it.
        self.events(&[Event::Keyboard(keyboard::Event::ModifiersChanged(command))]);
        self.events(&[Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Character("a".into()),
            location: Location::Standard,
            modifiers: command,
            text: None,
        })]);
        self.events(&[Event::Keyboard(keyboard::Event::ModifiersChanged(
            Modifiers::default(),
        ))]);
        self.key(Key::Named(Named::Backspace), None);
    }

    fn shot(&mut self, name: &str) -> PathBuf {
        self.draw();
        let scale = 2.0;
        let width = (self.size.width * scale) as u32;
        let height = (self.size.height * scale) as u32;
        let viewport = Viewport::with_physical_size(Size::new(width, height), scale as f64);
        let mut pixmap = tiny_skia::Pixmap::new(width, height).expect("pixmap");
        let mut mask = tiny_skia::Mask::new(width, height).expect("mask");
        let theme = self.app.theme();
        let background = theme.palette().background;
        self.primitives(|backend, primitives| {
            backend.draw(
                &mut pixmap.as_mut(),
                &mut mask,
                primitives,
                &viewport,
                &[Rectangle::with_size(Size::new(width as f32, height as f32))],
                background,
                &[] as &[String],
            );
        });
        // The backend writes softbuffer's 0RGB words: B, G, R, A in memory.
        let mut rgba = pixmap.take();
        for pixel in rgba.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
            pixel[3] = 255;
        }
        let path = self.shots.join(format!("{name}.png"));
        image::save_buffer(&path, &rgba, width, height, image::ColorType::Rgba8)
            .expect("write screenshot");
        path
    }
}

type DrawnText = (String, Rectangle, Rectangle);

fn collect_text(
    primitive: &Primitive,
    at: Transformation,
    clip: Rectangle,
    out: &mut Vec<DrawnText>,
) {
    let mut push = |text: String, bounds: Rectangle| out.push((text, bounds, clip));
    match primitive {
        // `bounds` is the anchor point and the whole layout box (a pick
        // list's arrow gets the list's width), so measure the glyphs.
        Primitive::Text {
            content,
            bounds,
            size,
            line_height,
            font,
            horizontal_alignment,
            vertical_alignment,
            shaping,
            ..
        } => {
            use iced::advanced::text::Paragraph as _;
            use iced::alignment::{Horizontal, Vertical};
            let ink =
                iced::advanced::graphics::text::Paragraph::with_text(iced::advanced::text::Text {
                    content,
                    bounds: Size::INFINITY,
                    size: *size,
                    line_height: *line_height,
                    font: *font,
                    horizontal_alignment: Horizontal::Left,
                    vertical_alignment: Vertical::Top,
                    shaping: *shaping,
                })
                .min_bounds();
            let x = match horizontal_alignment {
                Horizontal::Left => bounds.x,
                Horizontal::Center => bounds.x - ink.width / 2.0,
                Horizontal::Right => bounds.x - ink.width,
            };
            let y = match vertical_alignment {
                Vertical::Top => bounds.y,
                Vertical::Center => bounds.y - ink.height / 2.0,
                Vertical::Bottom => bounds.y - ink.height,
            };
            push(content.clone(), Rectangle::new(Point::new(x, y), ink) * at)
        }
        Primitive::Paragraph {
            paragraph,
            position,
            ..
        } => {
            let Some(strong) = paragraph.upgrade() else {
                return;
            };
            let text: Vec<&str> = strong
                .buffer()
                .lines
                .iter()
                .map(|line| line.text())
                .collect();
            let size = paragraph.min_bounds;
            let x = match paragraph.horizontal_alignment {
                iced::alignment::Horizontal::Left => position.x,
                iced::alignment::Horizontal::Center => position.x - size.width / 2.0,
                iced::alignment::Horizontal::Right => position.x - size.width,
            };
            let y = match paragraph.vertical_alignment {
                iced::alignment::Vertical::Top => position.y,
                iced::alignment::Vertical::Center => position.y - size.height / 2.0,
                iced::alignment::Vertical::Bottom => position.y - size.height,
            };
            push(text.join("\n"), Rectangle::new(Point::new(x, y), size) * at);
        }
        Primitive::Group { primitives } => {
            for primitive in primitives {
                collect_text(primitive, at, clip, out);
            }
        }
        Primitive::Clip { bounds, content } => {
            let inner = clip
                .intersection(&(*bounds * at))
                .unwrap_or(Rectangle::new(Point::ORIGIN, Size::ZERO));
            collect_text(content, at, inner, out)
        }
        Primitive::Cache { content } => collect_text(content, at, clip, out),
        Primitive::Transform {
            transformation,
            content,
        } => collect_text(content, at * *transformation, clip, out),
        _ => {}
    }
}

/// A 1280x720 PNG with a gradient, standing in for a video's thumbnail.
fn thumbnail_png() -> Vec<u8> {
    let image = image::RgbaImage::from_fn(1280, 720, |x, y| {
        image::Rgba([(x / 5) as u8, (y / 3) as u8, 160, 255])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image)
        .write_to(&mut out, image::ImageOutputFormat::Png)
        .expect("encode PNG");
    out.into_inner()
}

/// A loopback HTTP server for one media file. Each response is sent in
/// chunks `pause` apart, so a download can be kept running on purpose.
fn serve(rt: &tokio::runtime::Runtime, body: Arc<Vec<u8>>, pause: Duration) -> String {
    serve_as(rt, body, pause, "video/mp4")
}

fn serve_as(
    rt: &tokio::runtime::Runtime,
    body: Arc<Vec<u8>>,
    pause: Duration,
    content_type: &'static str,
) -> String {
    serve_with(rt, body, pause, content_type, usize::MAX)
}

/// Answers the first `ok` requests, then `404 Not Found`.
fn serve_with(
    rt: &tokio::runtime::Runtime,
    body: Arc<Vec<u8>>,
    pause: Duration,
    content_type: &'static str,
    ok: usize,
) -> String {
    let answered = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let listener = rt
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .expect("bind");
    let port = listener.local_addr().expect("addr").port();
    rt.spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let body = Arc::clone(&body);
            let answered = Arc::clone(&answered);
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut buf = [0u8; 1024];
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    match socket.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => request.extend_from_slice(&buf[..n]),
                    }
                }
                if answered.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= ok {
                    let gone = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                    let _ = socket.write_all(gone.as_bytes()).await;
                    return;
                }
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                if socket.write_all(head.as_bytes()).await.is_err() {
                    return;
                }
                for chunk in body.chunks(16 * 1024) {
                    if socket.write_all(chunk).await.is_err() {
                        return;
                    }
                    tokio::time::sleep(pause).await;
                }
            });
        }
    });
    format!("http://127.0.0.1:{port}")
}

#[derive(Clone)]
struct LogSink(Arc<Mutex<Vec<u8>>>);

impl Write for LogSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn dump_texts(h: &mut Harness, name: &str) {
    let mut out = String::new();
    for (text, bounds) in h.texts() {
        out.push_str(&format!(
            "{:>6.1} {:>6.1} {:>6.1} {:>6.1}  {text:?}\n",
            bounds.x, bounds.y, bounds.width, bounds.height
        ));
    }
    std::fs::write(h.shots.join(format!("{name}.txt")), out).expect("write text dump");
}

fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(files_under(&path));
        } else {
            out.push(path);
        }
    }
    out
}

/// The id of the task whose title is `title`, from the app's own events.
fn task_id(seen: &[String], title: &str) -> Option<String> {
    let marker = format!("video_info: VideoInfo {{ id: \"{title}\"");
    seen.iter()
        .filter(|m| m.contains("DownloadStarted") && m.contains(&marker))
        .find_map(|m| {
            m.split("task_id: \"")
                .nth(1)?
                .split('"')
                .next()
                .map(str::to_string)
        })
}

/// How many times `title`'s task reported `status`.
fn status_count(seen: &[String], title: &str, status: &str) -> usize {
    let Some(id) = task_id(seen, title) else {
        return 0;
    };
    let event = format!("TaskStatusUpdated {{ task_id: \"{id}\", status: \"{status}\" }}");
    seen.iter().filter(|m| m.contains(&event)).count()
}

/// A saved setting, read from the app's database without writing to it.
fn read_setting(rt: &tokio::runtime::Runtime, db: &Path, key: &str) -> Option<String> {
    let db = db.to_path_buf();
    let key = key.to_string();
    rt.block_on(async move {
        use sqlx::sqlite::SqliteConnectOptions;
        let pool = sqlx::SqlitePool::connect_with(
            SqliteConnectOptions::new().filename(&db).read_only(true),
        )
        .await
        .expect("open the app's database read-only");
        sqlx::query_scalar::<_, String>("SELECT value FROM settings WHERE key = ?")
            .bind(key)
            .fetch_optional(&pool)
            .await
            .expect("read the setting")
    })
}

/// Index of the first status event `status` for `title`'s task.
fn status_at(seen: &[String], title: &str, status: &str) -> Option<usize> {
    let id = task_id(seen, title)?;
    let event = format!("TaskStatusUpdated {{ task_id: \"{id}\", status: \"{status}\" }}");
    seen.iter().position(|m| m.contains(&event))
}

/// Settings' tabs, in order.
const SECTIONS: [&str; 6] = [
    "General",
    "Downloads",
    "Appearance",
    "Updates",
    "Privacy",
    "Advanced",
];

/// New Download's field, shown while it is empty.
const URL_FIELD: &str = "Paste a link here";

/// New Download: type a link and press Enter to check it; once it is ready,
/// Enter again starts it.
fn check_link(h: &mut Harness, url: &str) {
    h.click(URL_FIELD);
    h.type_text(url);
    h.key(Key::Named(Named::Enter), Some("\r"));
    h.wait_until("the link to be checked", Duration::from_secs(20), |h| {
        h.shows("Save to")
    });
}

fn download_link(h: &mut Harness, url: &str) {
    check_link(h, url);
    h.key(Key::Named(Named::Enter), Some("\r"));
}

#[test]
fn gui_scenarios() {
    // Before any thread exists: the app's data folder and Downloads follow $HOME.
    let home = tempfile::tempdir().expect("temp home");
    std::env::set_var("HOME", home.path());
    for var in ["XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_DOWNLOAD_DIR"] {
        std::env::remove_var(var);
    }
    let data = rustloader::utils::get_database_path();
    assert!(
        data.starts_with(home.path()),
        "refusing to run: the database would be {data:?}, outside the temporary home"
    );
    rustloader::utils::check_app_data_ready().expect("data folder");

    let log = Arc::new(Mutex::new(Vec::new()));
    let sink = LogSink(Arc::clone(&log));
    let _ = tracing_subscriber::fmt()
        .with_writer(move || sink.clone())
        .with_ansi(false)
        .try_init();

    // A stand-in yt-dlp, first on PATH before the backend looks for one:
    // it extracts a page with one format and then fails to resolve that
    // format's URL, so a download fails after a successful extraction.
    let bin = home.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(
        bin.join("yt-dlp"),
        "#!/bin/sh\nfor a; do last=$a; done\n\
         case \" $* \" in\n\
         *' --version '*) echo 2026.11.01 ;;\n\
         *' --dump-json '*) title='stub page'; extra=''; case $last in *slow-check*) sleep 2 ;; *thumb-page*) extra=',\"thumbnail\":\"'\"$last\"'.png\",\"duration\":213,\"uploader\":\"Stub Channel\"' ;; *long-title*) title='An unusually long video title that keeps going well past the width of the card so it has to wrap onto a second line, part 2 of 3' ;; *signin*) echo \"ERROR: [vimeo] 1: The web client only works when logged-in\" >&2; exit 1 ;; *offline*) echo \"ERROR: [generic] Unable to download webpage: Connection refused\" >&2; exit 1 ;; esac; printf '{\"id\":\"stub\",\"title\":\"%s\",\"webpage_url\":\"%s\"%s,\"formats\":[{\"format_id\":\"18\",\"ext\":\"mp4\",\"url\":\"http://127.0.0.1:9/x.mp4\",\"vcodec\":\"avc1\",\"acodec\":\"mp4a\"}]}\\n' \"$title\" \"$last\" \"$extra\" ;;\n\
         *) case $last in *gone*) echo \"ERROR: [generic] gone-clip: Unable to download webpage: HTTP Error 404: Not Found\" >&2; exit 1 ;; esac\n\
            echo \"ERROR: [generic] stub: Requested format is not available for $last\" >&2; exit 1 ;;\n\
         esac\n",
    )
    .unwrap();
    let mut perms = std::fs::metadata(bin.join("yt-dlp")).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
    std::fs::set_permissions(bin.join("yt-dlp"), perms).unwrap();
    let path = std::env::var("PATH").unwrap_or_default();
    std::env::set_var("PATH", format!("{}:{path}", bin.display()));

    let shots = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("gui-headless");
    let _ = std::fs::remove_dir_all(&shots);
    std::fs::create_dir_all(&shots).expect("screenshot folder");

    let mut h = Harness::new(shots.clone());
    h.settle(Duration::from_millis(300), Duration::from_secs(5));

    // UI-01: the status line is drawn under the page.
    let ready = h.find("Ready");
    assert!(
        ready.y > WINDOW.height - 60.0,
        "status line not at the bottom: {ready:?}"
    );
    h.shot("01-startup");
    dump_texts(&mut h, "01-startup");
    // The icons draw: four in the sidebar, more on the empty page.
    let (_, icons) = h.pictures();
    assert!(icons >= 6, "only {icons} icons drawn");

    // UI-04: a download that fails after its page was extracted keeps its
    // URL in the field, so it can be fixed and tried again.
    let page = serve_as(
        &h.rt,
        Arc::new(b"<html></html>".to_vec()),
        Duration::ZERO,
        "text/html",
    );
    // A long link with no break opportunities: it must stay inside the field
    // and the Details text, at every window size.
    let page_url = format!("{page}/watch/{}", "0123456789abcdef".repeat(20));
    check_link(&mut h, &page_url);
    h.shot("01a-page-ready");
    assert!(h.shows("stub page"), "the checked page's title is shown");
    // No thumbnail reported: a placeholder icon, not an empty frame.
    assert!(h.thumbnail().is_none(), "a thumbnail out of nowhere");
    h.key(Key::Named(Named::Enter), Some("\r"));
    h.wait_until("the start to fail", Duration::from_secs(20), |h| {
        h.seen
            .iter()
            .any(|m| m.contains("stub: Requested format is not available"))
    });
    h.settle(Duration::from_millis(200), Duration::from_secs(2));
    h.shot("01b-start-failed");
    assert!(
        h.shows(&page_url),
        "the URL was cleared although nothing started"
    );
    assert!(
        h.texts().iter().any(|(text, _)| text == "Download"),
        "the button stays busy after the failure"
    );
    assert!(
        h.shows("Couldn't prepare this link") && h.shows("Try Again"),
        "the failure is explained with a way to retry"
    );
    assert!(
        !h.shows("stub: Requested"),
        "details stay folded until asked for"
    );
    h.click("Details");
    assert!(
        h.shows("stub: Requested format is not available"),
        "Details shows the cause"
    );
    h.shot("01c-failure-details");
    for size in [
        Size::new(900.0, 600.0),
        Size::new(1280.0, 800.0),
        Size::new(1440.0, 900.0),
    ] {
        h.size = size;
        let out = h.overflowing(&[&page_url]);
        assert!(out.is_empty(), "text past the window at {size:?}: {out:?}");
        let over = h.overlapping();
        assert!(
            over.is_empty(),
            "text drawn over text at {size:?}: {over:?}"
        );
        h.scroll_down(Point::new(size.width / 2.0, size.height / 2.0));
        let button = h.find("Download");
        assert!(
            button.x + button.width <= size.width && button.y + button.height <= size.height,
            "Download out of reach at {size:?}: {button:?}"
        );
        h.shot(&format!("01d-failure-{}x{}", size.width, size.height));
    }
    h.size = WINDOW;
    h.scroll_up(Point::new(560.0, 300.0));
    h.click("Hide details");
    assert!(
        !h.shows("stub: Requested"),
        "Hide details folds the cause away"
    );
    h.click("Clear");
    assert!(h.shows(URL_FIELD), "Clear empties the field");
    assert!(!h.shows("Couldn't prepare"), "Clear dismisses the failure");

    // A page whose extractor reports a thumbnail shows it on the card, with
    // the video's length and channel.
    let pictures = serve_as(
        &h.rt,
        Arc::new(thumbnail_png()),
        Duration::ZERO,
        "image/png",
    );
    let thumb_page = format!("{pictures}/watch/thumb-page");
    check_link(&mut h, &thumb_page);
    h.wait_until("the thumbnail", Duration::from_secs(10), |h| {
        h.thumbnail().is_some()
    });
    assert!(
        h.shows_exact("3:33") && h.shows_exact("Stub Channel"),
        "the video's length and channel are shown"
    );
    h.shot("01e-thumbnail");
    h.click("Clear");
    assert!(h.thumbnail().is_none(), "Clear left the thumbnail behind");

    // A long title wraps inside the card at every window size.
    let long_title = format!("{page}/watch/long-title");
    check_link(&mut h, &long_title);
    for size in [
        Size::new(900.0, 600.0),
        Size::new(1280.0, 800.0),
        Size::new(1440.0, 900.0),
    ] {
        h.size = size;
        let out = h.overflowing(&[&long_title]);
        assert!(out.is_empty(), "text past the card at {size:?}: {out:?}");
        let over = h.overlapping();
        assert!(over.is_empty(), "text over text at {size:?}: {over:?}");
        h.shot(&format!("01f-long-title-{}x{}", size.width, size.height));
    }
    h.size = WINDOW;
    h.click("Clear");

    // A torrent link gets an honest summary and nothing to start.
    h.click(URL_FIELD);
    h.type_text(
        "magnet:?xt=urn:btih:0123456789ABCDEF0123456789ABCDEF01234567&dn=Example+Image&tr=udp%3A%2F%2Ft.example%3A80",
    );
    h.key(Key::Named(Named::Enter), Some("\r"));
    h.wait_until("the torrent card", Duration::from_secs(5), |h| {
        h.shows("can't download torrents")
    });
    assert!(
        h.shows("Example Image") && h.shows("0123456789ab") && h.shows("1 tracker"),
        "the torrent's name, hash and trackers are shown"
    );
    let pressed = |h: &Harness| {
        h.seen
            .iter()
            .filter(|m| *m == "DownloadButtonPressed")
            .count()
    };
    let before = pressed(&h);
    h.click("Download");
    assert_eq!(pressed(&h), before, "Download is live for a torrent");
    h.shot("01g-torrent");
    h.click("Clear");

    // UI-05: Enter in the URL field starts the download.
    let body: Arc<Vec<u8>> = Arc::new((0..256 * 1024u32).map(|i| (i % 251) as u8).collect());
    let fast = serve(&h.rt, Arc::clone(&body), Duration::ZERO);
    let downloads = home.path().join("Downloads");
    check_link(&mut h, &format!("{fast}/enter-key-clip.mp4"));
    assert!(h.shows("Direct file"), "a direct file is recognized as one");
    assert!(!h.shows("Quality"), "no video choices for a plain file");
    h.shot("02-file-ready");
    // Advanced options open on request, every label laid out in full.
    h.click("Advanced options");
    let label = h.find("Ignore certificate errors (unsafe, this download only)");
    assert!(label.height > 10.0, "checkbox label squeezed to {label:?}");
    h.shot("02b-advanced");
    let over = h.overlapping();
    assert!(over.is_empty(), "text drawn over text: {over:?}");
    h.click("Advanced options");
    let presses = |h: &Harness| {
        h.seen
            .iter()
            .filter(|m| *m == "DownloadButtonPressed")
            .count()
    };
    let before = presses(&h);
    h.click("Download");
    assert_eq!(presses(&h), before + 1, "the Download button sent nothing");
    let saved_as = |dir: &Path, name: &str, body: &[u8]| {
        files_under(dir).into_iter().find(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().contains(name))
                && std::fs::read(p).ok().as_deref() == Some(body)
        })
    };
    h.wait_until(
        "the Enter download on disk",
        Duration::from_secs(30),
        |_| saved_as(&downloads, "enter-key-clip", &body).is_some(),
    );
    h.settle(Duration::from_millis(500), Duration::from_secs(5));
    h.shot("03-download-done");
    dump_texts(&mut h, "03-download-done");
    // The finished download is on the Queue screen, in full view at the
    // default window size.
    h.click_prefix("Queue");
    let row = h.find("enter-key-clip");
    let open = h.find("Open File");
    assert!(
        row.y > 0.0 && open.y + open.height < WINDOW.height - 40.0,
        "download row not on screen: title {row:?}, button {open:?}"
    );
    h.shot("03b-queue");
    h.click("New Download");

    // A link checked while another check runs replaces it (R-1): it is
    // answered without waiting for the older check to end.
    h.click(URL_FIELD);
    h.type_text(&format!("{page}/slow-check"));
    h.key(Key::Named(Named::Enter), Some("\r"));
    assert!(
        h.shows("Checking your link…"),
        "the slow check did not start"
    );
    h.select_all_and_delete();
    h.type_text(&format!("{fast}/queued-check.mp4"));
    h.key(Key::Named(Named::Enter), Some("\r"));
    // An answer that names a replaced check is not this link's: the check
    // still running is not ended by it.
    h.handle(Message::BackendEventReceived(Box::new(
        rustloader::backend::BackendEvent::ExtractionCompleted {
            id: 0,
            result: Err("an older link's failure".to_string()),
        },
    )));
    assert!(
        h.shows("Checking your link…"),
        "a replaced check's answer ended the running check"
    );
    h.wait_until("the queued check", Duration::from_secs(20), |h| {
        h.shows("queued-check") && h.shows("Direct file")
    });
    assert!(
        !h.seen
            .iter()
            .any(|m| m.contains("ExtractionCompleted") && m.contains("slow-check")),
        "the replaced check was waited for"
    );
    h.click("Clear");

    // "Ignore certificate errors" belongs to the card it was ticked on.
    // The event log records each queued task's choice.
    const UNSAFE: &str = "Ignore certificate errors (unsafe, this download only)";
    let start_and_finish = |h: &mut Harness, name: &str| {
        h.click("Download");
        h.wait_until(name, Duration::from_secs(30), |h| {
            h.seen
                .iter()
                .any(|m| m.contains("DownloadCompleted") && m.contains(name))
        });
    };
    check_link(&mut h, &format!("{fast}/tls-ticked.mp4"));
    h.click("Advanced options");
    h.click(UNSAFE);
    // Another link's failed start doesn't end this one (UI-13): this link is
    // still cleared from the field once its own download is queued.
    h.click("Download");
    h.handle(Message::BackendEventReceived(Box::new(
        rustloader::backend::BackendEvent::StartFailed {
            url: "https://elsewhere.example/other.mp4".to_string(),
            error: "refused".to_string(),
        },
    )));
    assert!(
        !h.shows("Couldn't prepare this link"),
        "another link's failed start ended this one"
    );
    h.wait_until("tls-ticked", Duration::from_secs(30), |h| {
        h.seen
            .iter()
            .any(|m| m.contains("DownloadCompleted") && m.contains("tls-ticked"))
    });
    assert!(!h.shows("Save to"), "the link stayed after it was queued");
    check_link(&mut h, &format!("{fast}/tls-cleared.mp4"));
    h.click(UNSAFE);
    h.click("Clear");
    check_link(&mut h, &format!("{fast}/tls-cleared.mp4"));
    start_and_finish(&mut h, "tls-cleared");
    check_link(&mut h, &format!("{fast}/tls-folded.mp4"));
    h.click(UNSAFE);
    h.click("Advanced options");
    h.click("Advanced options");
    start_and_finish(&mut h, "tls-folded");
    let events: String = files_under(home.path())
        .into_iter()
        .filter(|p| p.file_name().is_some_and(|n| n == "events.jsonl"))
        .map(|p| std::fs::read_to_string(p).unwrap())
        .collect();
    let unsafe_for = |name: &str| -> bool {
        let added: Vec<&str> = events
            .lines()
            .filter(|l| l.contains("TaskAdded") && l.contains(name))
            .collect();
        assert_eq!(added.len(), 1, "one TaskAdded for {name}: {added:?}");
        added[0].contains("\"insecure_tls\":true")
    };
    assert!(
        unsafe_for("tls-ticked"),
        "the ticked download ignored the opt-in"
    );
    assert!(!unsafe_for("tls-cleared"), "the opt-in outlived its card");
    assert!(
        !unsafe_for("tls-folded"),
        "the opt-in stayed on out of sight"
    );

    h.size = Size::new(900.0, 1000.0);
    h.shot("04-tall");
    dump_texts(&mut h, "04-tall");
    h.size = WINDOW;

    // Every Settings section fits: nothing cut off, nothing drawn over
    // anything else (UI-10: the folder path stays inside its field).
    h.click("Settings");
    let folder = downloads.to_string_lossy().to_string();
    for section in SECTIONS {
        h.click(section);
        let over = h.overlapping();
        assert!(over.is_empty(), "{section}: text drawn over text: {over:?}");
        let cut = h.overflowing(&[&folder]);
        assert!(cut.is_empty(), "{section}: text cut off: {cut:?}");
        h.shot(&format!("05-settings-{}", section.to_lowercase()));
        dump_texts(&mut h, &format!("05-settings-{}", section.to_lowercase()));
    }
    assert!(!h.shows("← Back"), "the sidebar is the way back");

    // UI-02: releasing the slider applies the limit to the running queue.
    h.click("Downloads");
    const LIMIT: &str = "Max concurrent downloads";
    let label = h.find(LIMIT);
    let (value, value_at) = h.value_beside(LIMIT);
    assert_eq!(value, "5", "unexpected default limit");
    // The slider spans the row under its label (spacing + half its height).
    let rail_y = label.y + label.height + 19.0;
    let rail = (label.x, value_at.x + value_at.width);
    let at = |value: f32| Point::new(rail.0 + (value - 1.0) / 9.0 * (rail.1 - rail.0), rail_y);
    h.drag(at(5.0), at(1.0));
    assert_eq!(h.value_beside(LIMIT).0, "1", "slider did not move to 1");
    assert!(
        h.seen.iter().any(|m| m == "ApplyLimits"),
        "release sent no ApplyLimits"
    );
    h.wait_until("the queue to take limit 1", Duration::from_secs(5), |_| {
        String::from_utf8_lossy(&log.lock().unwrap()).contains("max_concurrent=1")
    });
    h.shot("06-slider-1");

    // Two slow downloads: with limit 1 the second waits; raising the limit
    // starts it while the first is still running, without a restart.
    let slow_body: Arc<Vec<u8>> = Arc::new(vec![7u8; 512 * 1024]);
    // About 13 s each: room for the steps below on a slow CI runner.
    let slow = serve(&h.rt, Arc::clone(&slow_body), Duration::from_millis(400));
    h.click("New Download");
    for name in ["slow-a", "slow-b"] {
        download_link(&mut h, &format!("{slow}/{name}.mp4"));
        h.wait_until("the task to be queued", Duration::from_secs(10), |h| {
            task_id(&h.seen, name).is_some()
        });
    }
    h.wait_until("slow-a to download", Duration::from_secs(10), |h| {
        status_at(&h.seen, "slow-a", "Downloading").is_some()
    });
    h.settle(Duration::from_millis(100), Duration::from_secs(1));
    assert!(
        status_at(&h.seen, "slow-b", "Downloading").is_none(),
        "limit 1 ran two downloads at once"
    );
    h.click("Settings");
    h.drag(at(1.0), at(2.0));
    assert_eq!(h.value_beside(LIMIT).0, "2", "slider did not move to 2");
    h.wait_until("slow-b to start", Duration::from_secs(10), |h| {
        status_at(&h.seen, "slow-b", "Downloading").is_some()
    });
    let finished_a = status_at(&h.seen, "slow-a", "Completed");
    assert!(
        finished_a.is_none(),
        "slow-b only started after slow-a finished, so the new limit did not apply"
    );

    // UI-01 + UI-03: save a new download folder; the next download goes there.
    let chosen = home.path().join("Chosen Folder");
    std::fs::create_dir_all(&chosen).unwrap();
    let field = h.find(&downloads.to_string_lossy());
    h.click_at(field.center());
    h.select_all_and_delete();
    h.type_text(&chosen.to_string_lossy());
    h.click("Save Settings");
    h.wait_until("\"Settings saved\"", Duration::from_secs(5), |h| {
        h.shows("Settings saved")
    });
    let saved = h.find("Settings saved");
    assert!(
        saved.y > WINDOW.height - 60.0,
        "status line not at the bottom: {saved:?}"
    );
    h.shot("07-settings-saved");
    download_link(&mut h, &format!("{fast}/chosen-clip.mp4"));
    // Completion is reported after the organizer has moved the file; before
    // that it briefly sits at the folder's top level.
    h.wait_until("chosen-clip to complete", Duration::from_secs(30), |h| {
        h.seen
            .iter()
            .any(|m| m.contains("DownloadCompleted") && m.contains("chosen-clip"))
    });
    let in_chosen = saved_as(&chosen, "chosen-clip", &body).expect("chosen-clip on disk");
    assert!(
        in_chosen.starts_with(chosen.join("Rustloader")),
        "organized outside the chosen folder: {in_chosen:?}"
    );

    // UI-06: opening a folder that no longer exists is reported, not ignored.
    h.wait_until("both slow downloads", Duration::from_secs(30), |h| {
        status_at(&h.seen, "slow-a", "Completed").is_some()
            && status_at(&h.seen, "slow-b", "Completed").is_some()
    });
    h.settle(Duration::from_millis(300), Duration::from_secs(5));
    std::fs::remove_dir_all(chosen.join("Rustloader")).unwrap();
    h.click("History");
    h.settle(Duration::from_millis(300), Duration::from_secs(5));
    let row = h.find("chosen-clip");
    assert!(
        !h.shows("Unknown size"),
        "History lost the size of a finished download"
    );
    let folder_buttons: Vec<Rectangle> = h
        .texts()
        .into_iter()
        .filter(|(text, bounds)| text == "Show in Folder" && bounds.y > row.y)
        .map(|(_, bounds)| bounds)
        .collect();
    let button = folder_buttons
        .iter()
        .min_by(|a, b| a.y.total_cmp(&b.y))
        .expect("Show in Folder for the chosen-clip row");
    // The row's own path decides which folder opens; never open a real one.
    let shown = h
        .texts()
        .into_iter()
        .map(|(text, _)| text)
        .find(|text| text.contains("chosen-clip") && text.contains("Chosen Folder"))
        .expect("the chosen-clip row shows its path")
        .replace('\u{200B}', "");
    let target = Path::new(&shown).parent().unwrap().to_path_buf();
    assert!(
        !target.exists(),
        "{target:?} exists; clicking would open it"
    );
    h.click_at(button.center());
    assert!(
        h.shows("it no longer exists"),
        "the failed open was not reported plainly"
    );
    h.shot("08-open-failed");
    dump_texts(&mut h, "08-open-failed");
    let over = h.overlapping();
    assert!(over.is_empty(), "History: text drawn over text: {over:?}");
    let cut = h.overflowing(&[]);
    assert!(cut.is_empty(), "History: text cut off: {cut:?}");
    assert!(!h.shows("← Back"), "the sidebar is the way back");

    // A download that fails once queued: a short cause, the raw error only
    // in Details, and only actions that can help. The server answers the
    // link check, then 404s.
    let gone = serve_with(&h.rt, Arc::clone(&body), Duration::ZERO, "video/mp4", 1);
    h.click("New Download");
    download_link(&mut h, &format!("{gone}/gone-clip.mp4"));
    h.wait_until("gone-clip to fail", Duration::from_secs(30), |h| {
        task_id(&h.seen, "gone-clip").is_some_and(|id| {
            h.seen
                .iter()
                .any(|m| m.contains("DownloadFailed") && m.contains(&id))
        })
    });
    h.click_prefix("Queue");
    h.scroll_down(Point::new(560.0, 300.0));
    let visible: Vec<String> = h.texts().into_iter().map(|t| t.0).collect();
    // Exactly the message: the status line also quotes it, after "Download failed: ".
    assert!(
        visible
            .iter()
            .any(|t| t == "This video or file isn't available, or has been removed"),
        "the failed row explains the cause; failure: {:?}; visible: {visible:?}",
        h.seen.iter().find(|m| m.contains("DownloadFailed")),
    );
    assert!(!h.shows("404"), "the raw error stays in Details");
    // Every other row here is complete, and those show no speed.
    assert!(
        !h.shows("Paused") && !h.shows("MB/s"),
        "a failed row shows no progress"
    );
    assert!(
        !h.shows("Retry"),
        "retrying can't bring back a missing file"
    );
    assert!(
        h.shows("Start Over"),
        "advanced options are on: Start Over is offered"
    );
    h.click("Details");
    assert!(h.shows("404"), "Details shows the raw cause");
    let over = h.overlapping();
    assert!(over.is_empty(), "Queue: text drawn over text: {over:?}");
    let cut = h.overflowing(&[]);
    assert!(cut.is_empty(), "Queue: text cut off: {cut:?}");
    h.shot("09-queue-failed");
    h.click("Hide details");
    assert!(!h.shows("404"), "Hide details folds the raw cause away");
    dump_texts(&mut h, "09-queue-failed");

    // Simple use: Settings › General turns advanced options off everywhere.
    h.click("Settings");
    h.click("General");
    h.click("Show advanced options");
    h.click_prefix("Queue");
    h.scroll_down(Point::new(560.0, 300.0));
    assert!(h.shows_exact("gone-clip"), "the failed row is in view");
    assert!(!h.shows("Start Over"), "Start Over is an advanced option");
    h.shot("10-queue-simple");

    // M7: the Queue's controls on a live download. A slow file keeps it
    // running while it is paused, resumed and cancelled.
    let crawl = serve(
        &h.rt,
        Arc::new(vec![3u8; 512 * 1024]),
        Duration::from_millis(400),
    );
    h.click("New Download");
    download_link(&mut h, &format!("{crawl}/crawl-clip.mp4"));
    let status = |h: &Harness, s: &str| status_count(&h.seen, "crawl-clip", s);
    h.wait_until("crawl-clip to download", Duration::from_secs(10), |h| {
        status(h, "Downloading") >= 1
    });
    h.click_prefix("Queue");
    h.scroll_down(Point::new(560.0, 300.0));
    // A running row: its progress line, laid out without overlap.
    h.wait_until("crawl-clip's progress", Duration::from_secs(10), |h| {
        h.shows("MB/s")
    });
    let over = h.overlapping();
    assert!(
        over.is_empty(),
        "active Queue row: text over text: {over:?}"
    );
    h.shot("10a-queue-active");
    h.click_in_row("crawl-clip", "Pause");
    h.wait_until("Pause", Duration::from_secs(10), |h| {
        status(h, "Paused") >= 1
    });
    h.shot("10b-queue-paused");
    h.scroll_up(Point::new(560.0, 300.0));
    // Resume All also restarts failed downloads (gone-clip here).
    h.click("Resume All");
    h.wait_until("Resume All", Duration::from_secs(10), |h| {
        status(h, "Downloading") >= 2
    });
    h.scroll_down(Point::new(560.0, 300.0));
    h.click_in_row("crawl-clip", "Pause");
    h.wait_until("Pause again", Duration::from_secs(10), |h| {
        status(h, "Paused") >= 2
    });
    h.click_in_row("crawl-clip", "Resume");
    h.wait_until("Resume", Duration::from_secs(10), |h| {
        status(h, "Downloading") >= 3
    });
    h.click_in_row("crawl-clip", "Cancel");
    h.wait_until("Cancel", Duration::from_secs(10), |h| {
        status(h, "Cancelled") >= 1
    });
    h.settle(Duration::from_millis(200), Duration::from_secs(2));
    assert!(
        !h.shows_exact("crawl-clip"),
        "a cancelled download leaves the Queue"
    );

    // A failure retrying can help: Retry runs it again. Start Over (an
    // advanced option) removes it and checks its link on New Download.
    let flaky = serve_with(&h.rt, Arc::clone(&body), Duration::ZERO, "video/mp4", 1);
    h.click("New Download");
    let flaky_url = format!("{flaky}/flaky-clip.mp4");
    download_link(&mut h, &flaky_url);
    let failures = |h: &Harness| {
        task_id(&h.seen, "flaky-clip").map_or(0, |id| {
            h.seen
                .iter()
                .filter(|m| m.contains("DownloadFailed") && m.contains(&id))
                .count()
        })
    };
    h.wait_until("flaky-clip to fail", Duration::from_secs(30), |h| {
        failures(h) >= 1
    });
    h.click_prefix("Queue");
    h.scroll_down(Point::new(560.0, 300.0));
    h.click_in_row("flaky-clip", "Retry");
    h.wait_until("the retry to run and fail", Duration::from_secs(30), |h| {
        failures(h) >= 2
    });
    h.click("Settings");
    h.click("General");
    h.click("Show advanced options");
    h.click_prefix("Queue");
    h.scroll_down(Point::new(560.0, 300.0));
    h.click_in_row("flaky-clip", "Start Over");
    h.wait_until("its link checked again", Duration::from_secs(20), |h| {
        h.shows("Save to")
    });
    assert!(h.shows(&flaky_url), "Start Over puts the link back");
    h.click("Clear");
    h.click_prefix("Queue");
    assert!(
        !h.shows_exact("flaky-clip"),
        "Start Over removed the failed one"
    );

    // Clear Completed leaves the rest.
    h.scroll_up(Point::new(560.0, 300.0));
    h.click("Clear Completed");
    h.settle(Duration::from_millis(200), Duration::from_secs(2));
    assert!(
        !h.shows_exact("enter-key-clip"),
        "completed downloads leave the Queue"
    );
    assert!(h.shows_exact("gone-clip"), "a failed one stays");

    // History: Refresh reloads; Remove drops a record.
    h.click("History");
    let refresh_ready = |h: &mut Harness| h.texts().iter().any(|(t, _)| t == "Refresh");
    h.wait_until("History to load", Duration::from_secs(10), refresh_ready);
    let loads = |h: &Harness| {
        h.seen
            .iter()
            .filter(|m| m.starts_with("HistoryLoaded"))
            .count()
    };
    let before = loads(&h);
    h.click("Refresh");
    h.wait_until("History to reload", Duration::from_secs(5), |h| {
        loads(h) > before
    });
    h.wait_until(
        "Refresh to come back",
        Duration::from_secs(10),
        refresh_ready,
    );
    // Newest first: the reload brought the later downloads to the top.
    h.click_in_row("crawl-clip", "Remove");
    h.wait_until("crawl-clip to leave History", Duration::from_secs(5), |h| {
        !h.shows_exact("crawl-clip")
    });

    // A check that fails for a reason retrying can change offers Try Again,
    // which checks the link again.
    h.click("New Download");
    h.click(URL_FIELD);
    h.type_text(&format!("{page}/offline"));
    h.key(Key::Named(Named::Enter), Some("\r"));
    let failed_checks = |h: &Harness| {
        h.seen
            .iter()
            .filter(|m| m.contains("ExtractionCompleted") && m.contains("result: Err("))
            .count()
    };
    h.wait_until("the offline check", Duration::from_secs(20), |h| {
        h.shows("Can't reach the internet")
    });
    let before = failed_checks(&h);
    h.click("Try Again");
    h.wait_until("Try Again to check again", Duration::from_secs(20), |h| {
        failed_checks(h) > before
    });
    h.click("Clear");

    // A sign-in failure's action opens Settings › Privacy.
    h.click(URL_FIELD);
    h.type_text(&format!("{page}/signin"));
    h.key(Key::Named(Named::Enter), Some("\r"));
    h.wait_until("the sign-in failure", Duration::from_secs(20), |h| {
        h.shows("This site needs you to sign in")
    });
    h.click("Sign-in settings");
    assert!(h.shows("Sign in through a browser"), "Privacy is open");
    h.click("New Download");
    h.click("Clear");

    // Settings: a picker, two toggles and the connections slider, saved.
    h.click("Settings");
    h.click("General");
    h.click("Best Available");
    h.click("720p");
    h.click("Privacy");
    h.click("Offer to download links I copy");
    h.click("Updates");
    h.scroll_down(Point::new(560.0, 400.0));
    h.click("Check for updates on launch");
    h.scroll_up(Point::new(560.0, 400.0));
    h.click("Advanced");
    const CONNECTIONS: &str = "Connections per download";
    let label = h.find(CONNECTIONS);
    let (value, value_at) = h.value_beside(CONNECTIONS);
    assert_eq!(value, "16", "unexpected default connections");
    let rail_y = label.y + label.height + 19.0;
    let rail = (label.x, value_at.x + value_at.width);
    let at = |v: f32| Point::new(rail.0 + (v - 4.0) / 28.0 * (rail.1 - rail.0), rail_y);
    h.drag(at(16.0), at(8.0));
    let connections = h.value_beside(CONNECTIONS).0;
    assert_ne!(connections, "16", "the connections slider did not move");
    h.click("Save Settings");
    h.wait_until("\"Settings saved\"", Duration::from_secs(5), |h| {
        h.shows("Settings saved")
    });
    for (key, expected) in [
        ("quality", "720"),
        ("clipboard_monitoring", "true"),
        ("check_updates_on_launch", "false"),
        ("segments", connections.as_str()),
    ] {
        assert_eq!(
            read_setting(&h.rt, &data, key).as_deref(),
            Some(expected),
            "{key} was not saved"
        );
    }

    // Updates says only what a check found, in plain words. The network is
    // not used here: the checks' answers are handed to the app directly.
    h.click("Settings");
    h.click("Updates");
    assert!(
        h.shows(&format!(
            "This is Rustloader {}.",
            rustloader::utils::version::describe()
        )),
        "the running build is named"
    );
    assert!(
        h.shows("Checking for updates…"),
        "the launch checks are still out"
    );
    h.handle(Message::UpdateCheckCompleted(Err("no internet connection")));
    assert!(
        h.shows("no internet connection."),
        "a failed check says why"
    );
    assert!(
        !h.shows_exact("View Update"),
        "no release page without a release"
    );
    h.handle(Message::UpdateCheckCompleted(Ok(Some(
        rustloader::utils::update_check::UpdateInfo {
            version: "9.9.9".to_string(),
            html_url: "https://github.com/ibra2000sd/rustloader/releases/tag/v9.9.9".to_string(),
            asset_urls: Vec::new(),
        },
    ))));
    assert!(
        h.shows("Rustloader 9.9.9 is available"),
        "an update is named"
    );
    assert!(h.shows_exact("View Update"), "and its page is offered");
    assert!(
        h.shows_exact("Skip This Version"),
        "and it can be skipped here"
    );

    // Engine updates exist only in the macOS app; elsewhere the page says so.
    if cfg!(target_os = "macos") {
        // Download compatibility: no component names or versions on this page.
        // Update Now is never pressed here, since it downloads; outcomes are
        // handed in.
        h.handle(Message::EngineChecked(Ok((
            "2026.11.01".to_string(),
            "2099.01.02".to_string(),
        ))));
        h.scroll_down(Point::new(560.0, 400.0));
        assert!(h.shows("An update is available to improve download compatibility."));
        assert!(h.shows("Update Now"), "the update is offered");
        assert!(
            !h.shows("2099.01.02") && !h.shows("2026.11.01") && !h.shows("yt-dlp"),
            "no versions or component names in Updates"
        );
        let over = h.overlapping();
        assert!(over.is_empty(), "Updates: text drawn over text: {over:?}");
        h.shot("11-engine-available");
        h.handle(Message::EngineInstalled(Ok("2099.01.02".to_string())));
        assert!(
            h.shows("Update complete. It takes effect the next time you open Rustloader."),
            "installed, honestly"
        );
        // The technical part, and the way back, are under Diagnostics.
        h.click("Advanced");
        h.scroll_down(Point::new(560.0, 400.0));
        assert!(h.shows("Video engine: yt-dlp 2099.01.02 is installed and checked"));
        h.click("Use the included version");
        assert!(h.shows("Video engine: the included yt-dlp is used from the next launch."));
        h.click("Updates");
        h.scroll_down(Point::new(560.0, 400.0));
        assert!(h.shows("Rustloader goes back to its included version the next time it opens."));
        h.handle(Message::EngineChecked(Err(
            "no internet connection".to_string()
        )));
        assert!(h.shows("Unable to update: no internet connection."));
        assert!(
            !h.shows("Try Again"),
            "a failed check isn't a failed install"
        );
        let over = h.overlapping();
        assert!(over.is_empty(), "Updates: text drawn over text: {over:?}");
        h.shot("11-updates-available");
    } else {
        h.scroll_down(Point::new(560.0, 400.0));
        assert!(h.shows("On this system it is updated together with Rustloader."));
        assert!(
            !h.shows_exact("Update Now"),
            "no engine update offered here"
        );
    }

    // Diagnostics runs the tools the app would use: here, the stub yt-dlp.
    h.click("Advanced");
    h.scroll_down(Point::new(560.0, 400.0));
    h.click("Run diagnostics");
    h.wait_until("the diagnostics", Duration::from_secs(60), |h| {
        h.shows("Video engine (yt-dlp): 2026.11.01")
    });
    assert!(
        h.texts().iter().any(|(t, _)| t
            .replace('\u{200B}', "")
            .contains(&format!("{}", bin.join("yt-dlp").display()))),
        "the report names the yt-dlp it ran"
    );
    let over = h.overlapping();
    assert!(
        over.is_empty(),
        "Diagnostics: text drawn over text: {over:?}"
    );
    let cut = h.overflowing(&[&chosen.to_string_lossy()]);
    assert!(cut.is_empty(), "Diagnostics: text cut off: {cut:?}");
    h.shot("11-diagnostics");
    h.click("New Download");

    // New Download offers both updates, in plain words: Rustloader's own
    // (notify only) and download compatibility (installed in the app, macOS
    // only: elsewhere a check never finds one).
    let mac = cfg!(target_os = "macos");
    let release = || {
        Message::UpdateCheckCompleted(Ok(Some(rustloader::utils::update_check::UpdateInfo {
            version: "9.9.9".to_string(),
            html_url: "https://github.com/ibra2000sd/rustloader/releases/tag/v9.9.9".to_string(),
            asset_urls: Vec::new(),
        })))
    };
    h.handle(Message::EngineChecked(Ok((
        "2026.11.01".to_string(),
        "2099.01.02".to_string(),
    ))));
    assert!(
        h.shows_exact("A newer version of Rustloader is available."),
        "the banner offers the new version"
    );
    assert!(h.shows("Update available"));
    assert_eq!(h.shows_exact("Update Now"), mac);
    assert!(
        h.shows_exact("Download Update") && !h.shows("Install"),
        "Rustloader's own update is downloaded, never claimed to install itself"
    );
    // Download Update is not pressed here: it opens the browser.
    assert!(!h.shows("2099.01.02"), "no component version on the banner");
    let over = h.overlapping();
    assert!(
        over.is_empty(),
        "two banners: text drawn over text: {over:?}"
    );
    h.shot("11b-two-updates");
    // Rustloader's banner comes first: Later hides it for now, then the
    // compatibility banner's Later hides that one.
    let offered = |h: &mut Harness| h.shows_exact("A newer version of Rustloader is available.");
    h.click_in_row("Update available", "Later");
    assert!(!offered(&mut h), "Later hides Rustloader's banner");
    if mac {
        assert!(
            h.shows("An update is available to improve download compatibility."),
            "and only that one"
        );
        h.click_in_row("Update available", "Later");
    }
    assert!(
        !h.shows("An update is available to improve download compatibility."),
        "Later hides the compatibility banner"
    );
    // A later check offers it again; Skip This Version, in Settings (it
    // works after Later too), remembers the version, which is then not
    // offered again.
    h.handle(release());
    assert!(offered(&mut h), "a later check offers it again");
    h.click("Later");
    h.click("Settings");
    h.click("Updates");
    h.click("Skip This Version");
    assert!(h.shows("You skipped this version."), "Settings says so");
    assert!(!h.shows_exact("Skip This Version"));
    h.wait_until("the skip to be saved", Duration::from_secs(5), |h| {
        read_setting(&h.rt, &data, "update_skip_version").as_deref() == Some("9.9.9")
    });
    h.click("New Download");
    h.handle(release());
    assert!(!offered(&mut h), "a skipped version is not offered again");

    // Appearance: Light applies at once to every screen, each still fits,
    // and the choice is saved.
    let corner = |h: &mut Harness, name: &str| {
        let shot = image::open(h.shot(name)).expect("screenshot").to_rgb8();
        let (w, ht) = shot.dimensions();
        shot.get_pixel(w - 4, ht - 4).0
    };
    assert!(
        corner(&mut h, "11-dark")[0] < 40,
        "the default theme is dark"
    );
    h.click("Settings");
    h.click("Appearance");
    h.click("Light");
    assert!(
        corner(&mut h, "11-light-settings")[0] > 200,
        "Light did not repaint the window"
    );
    let chosen_folder = chosen.to_string_lossy().to_string();
    let mut screens: Vec<String> = SECTIONS.iter().map(|s| s.to_string()).collect();
    screens.extend(["New Download", "Queue", "History"].map(String::from));
    for screen in &screens {
        if screen == "Queue" {
            h.click_prefix("Queue");
        } else {
            h.click(screen);
        }
        let over = h.overlapping();
        assert!(
            over.is_empty(),
            "Light {screen}: text drawn over text: {over:?}"
        );
        let cut = h.overflowing(&[&chosen_folder]);
        assert!(cut.is_empty(), "Light {screen}: text cut off: {cut:?}");
        let shot = h.shot(&format!(
            "12-light-{}",
            screen.to_lowercase().replace(' ', "-")
        ));
        if screen == "Queue" {
            // Under the last card's clipped edge, beside the status line: the
            // window's own colour, not a card or its shadow leaking out.
            let image = image::open(shot).expect("screenshot").to_rgb8();
            let (w, ht) = image.dimensions();
            let [r, g, b] = image.get_pixel(w - 300, ht - 8).0;
            assert!(
                r >= 0xF3 && g >= 0xF0 && b >= 0xEB,
                "a card shows below the Queue's scroll area: {:?}",
                (r, g, b)
            );
        }
    }
    // The preview card in Light, thumbnail and all.
    h.click("New Download");
    check_link(&mut h, &thumb_page);
    h.wait_until("the thumbnail in Light", Duration::from_secs(10), |h| {
        h.thumbnail().is_some()
    });
    let over = h.overlapping();
    assert!(over.is_empty(), "Light preview: text over text: {over:?}");
    h.shot("12-light-thumbnail");
    h.click("Clear");
    // The save runs in the background; give it a moment.
    let mut saved = None;
    for _ in 0..20 {
        let db = data.clone();
        saved = h.rt.block_on(async move {
            use sqlx::sqlite::SqliteConnectOptions;
            let pool = sqlx::SqlitePool::connect_with(
                SqliteConnectOptions::new().filename(&db).read_only(true),
            )
            .await
            .expect("open the app's database read-only");
            sqlx::query_scalar::<_, String>("SELECT value FROM settings WHERE key = 'appearance'")
                .fetch_optional(&pool)
                .await
                .expect("read the setting")
        });
        if saved.is_some() {
            break;
        }
        h.settle(Duration::from_millis(100), Duration::from_millis(300));
    }
    assert_eq!(
        saved.as_deref(),
        Some("light"),
        "the theme choice was not saved"
    );

    // And back: Dark repaints at once and replaces the saved choice.
    h.click("Settings");
    h.click("Appearance");
    h.click("Dark");
    assert!(
        corner(&mut h, "13-dark-again")[0] < 40,
        "Dark did not repaint"
    );
    let mut saved = None;
    for _ in 0..20 {
        let db = data.clone();
        saved = h.rt.block_on(async move {
            use sqlx::sqlite::SqliteConnectOptions;
            let pool = sqlx::SqlitePool::connect_with(
                SqliteConnectOptions::new().filename(&db).read_only(true),
            )
            .await
            .expect("open the app's database read-only");
            sqlx::query_scalar::<_, String>("SELECT value FROM settings WHERE key = 'appearance'")
                .fetch_optional(&pool)
                .await
                .expect("read the setting")
        });
        if saved.as_deref() == Some("dark") {
            break;
        }
        h.settle(Duration::from_millis(100), Duration::from_millis(300));
    }
    assert_eq!(
        saved.as_deref(),
        Some("dark"),
        "switching back was not saved"
    );

    let _ = std::fs::write(shots.join("log.txt"), log.lock().unwrap().as_slice());
    let _ = std::fs::write(shots.join("messages.txt"), h.seen.join("\n"));
}

/// New Download's preview of a real YouTube video, with a real yt-dlp: the
/// thumbnail, title, site, length and channel. Needs the network, so it runs
/// only when asked, and alone (it sets `HOME` for the process):
///
/// `RUSTLOADER_REAL_TOOLS=dist/Rustloader.app/Contents/Resources/bin \
///  cargo test --test gui_headless real_youtube_preview -- --ignored`
#[test]
#[ignore = "needs the network and RUSTLOADER_REAL_TOOLS"]
fn real_youtube_preview() {
    let tools = std::env::var("RUSTLOADER_REAL_TOOLS")
        .expect("RUSTLOADER_REAL_TOOLS: a folder holding yt-dlp (and deno)");
    let tools = std::fs::canonicalize(tools).expect("RUSTLOADER_REAL_TOOLS exists");
    assert!(tools.join("yt-dlp").exists(), "no yt-dlp in {tools:?}");
    let home = tempfile::tempdir().expect("temp home");
    std::env::set_var("HOME", home.path());
    for var in ["XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_DOWNLOAD_DIR"] {
        std::env::remove_var(var);
    }
    let data = rustloader::utils::get_database_path();
    assert!(
        data.starts_with(home.path()),
        "refusing to run: the database would be {data:?}, outside the temporary home"
    );
    rustloader::utils::check_app_data_ready().expect("data folder");
    let path = std::env::var("PATH").unwrap_or_default();
    std::env::set_var("PATH", format!("{}:{path}", tools.display()));

    let shots = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("gui-headless-real");
    let _ = std::fs::remove_dir_all(&shots);
    std::fs::create_dir_all(&shots).expect("screenshot folder");
    let mut h = Harness::new(shots);
    h.settle(Duration::from_millis(300), Duration::from_secs(5));

    // "Me at the zoo": 19 seconds, uploaded by jawed.
    h.click(URL_FIELD);
    h.type_text("https://www.youtube.com/watch?v=jNQXAC9IVRw");
    h.key(Key::Named(Named::Enter), Some("\r"));
    // A fresh binary's first launch can take a minute on macOS.
    h.wait_until("the video to be checked", Duration::from_secs(180), |h| {
        h.shows("Save to")
    });
    h.wait_until("its thumbnail", Duration::from_secs(30), |h| {
        h.thumbnail().is_some()
    });
    assert!(
        h.shows_exact("YouTube") && h.shows_exact("0:19") && h.shows_exact("jawed"),
        "site, length and channel: {:?}",
        h.texts().into_iter().map(|t| t.0).collect::<Vec<_>>()
    );
    assert!(h.shows("Me at the zoo"), "the title is shown");
    let over = h.overlapping();
    assert!(over.is_empty(), "text over text: {over:?}");
    h.shot("real-youtube-dark");

    h.click("Settings");
    h.click("Appearance");
    h.click("Light");
    h.click("New Download");
    let over = h.overlapping();
    assert!(over.is_empty(), "Light: text over text: {over:?}");
    h.shot("real-youtube-light");
}
