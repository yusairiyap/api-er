//! Takes the pictures for the banner in the README, see docs/BRAND.md: the real window on its real renderer, which is never shown.
//! `cargo test -p api-er -- --ignored take_the_pictures`

use crate::logs_view::LOGS_TAB;
use crate::state::{Go, state};
use crate::ui::*;
use crate::{shell, state, suggest};
use api_er_core::logs::{Chip, Term, Use};
use api_er_core::store::{LogSet, Look, Mode, Settings, Store, Tools};
use api_er_core::*;
use gpui_kit::base::Root;
use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

const PORT: u16 = 4010;
const SIZE: (f32, f32) = (1360., 860.);

/// A coffee shop that answers on this computer only.
fn shop() {
    for host in ["127.0.0.1", "[::1]"] {
        let Ok(l) = std::net::TcpListener::bind(format!("{host}:{PORT}")) else { continue };
        std::thread::spawn(move || {
            for (n, c) in l.incoming().flatten().enumerate() {
                std::thread::spawn(move || serve(c, n as u64 + 1));
            }
        });
    }
}

fn serve(mut c: std::net::TcpStream, seed: u64) -> Option<()> {
    let _ = c.set_nodelay(true);
    let mut r = BufReader::new(c.try_clone().ok()?);
    let mut dice = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    loop {
        let mut first = String::new();
        if r.read_line(&mut first).ok()? == 0 {
            return None;
        }
        let mut long = 0;
        loop {
            let mut h = String::new();
            r.read_line(&mut h).ok()?;
            if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                long = v.trim().parse().ok()?;
            }
            if h.trim().is_empty() {
                break;
            }
        }
        r.read_exact(&mut vec![0; long]).ok()?;
        dice ^= dice << 13;
        dice ^= dice >> 7;
        dice ^= dice << 17;
        let mut wait = 6 + dice % 14 + if dice.is_multiple_of(23) { 45 } else { 0 };
        let mut words = first.split(' ');
        let (method, path) = (words.next()?, words.next()?);
        let (status, body) = if method == "POST" {
            (
                "201 Created",
                r#"{"id":1042,"status":"brewing","customer":"Ada","items":[{"drink":"Flat white","size":"large","milk":"oat","price":4.5},{"drink":"Espresso","size":"single","milk":null,"price":2.2}],"total":6.7,"ready_in_seconds":180,"loyalty":{"points":67,"free_coffee":false}}"#,
            )
        } else if method == "DELETE" {
            ("204 No Content", "")
        } else if path.starts_with("/drinks") {
            (
                "200 OK",
                r#"{"drinks":[{"id":1,"name":"Flat white","price":4.5,"hot":true},{"id":2,"name":"Espresso","price":2.2,"hot":true},{"id":3,"name":"Cold brew","price":4.8,"hot":false}],"page":1,"pages":4}"#,
            )
        } else if path.starts_with("/till") {
            wait += 60;
            ("503 Service Unavailable", r#"{"error":"The till is out of paper"}"#)
        } else {
            ("200 OK", r#"{"id":1042,"status":"ready","customer":"Ada","total":6.7}"#)
        };
        std::thread::sleep(Duration::from_millis(wait));
        let answer = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nX-Barista: Grace\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        c.write_all(answer.as_bytes()).ok()?;
    }
}

fn request(name: &str, method: &str, path: &str, post: &str) -> Request {
    Request {
        name: name.into(),
        method: method.into(),
        url: format!("{{{{host}}}}{path}"),
        scripts: Scripts { pre: String::new(), post: post.into() },
        ..Default::default()
    }
}

const ORDER: &str = r#"{
  "customer": "{{customer}}",
  "items": [
    { "drink": "Flat white", "size": "large", "milk": "oat" },
    { "drink": "Espresso", "size": "single" }
  ],
  "reference": "{{$guid}}"
}"#;

const CHECKS: &str = r#"const order = pm.response.json();

pm.test("The coffee is brewing", () => {
    pm.response.to.have.status(201);
    pm.expect(order.status).to.eql("brewing");
});

pm.test("Oat milk, as asked", () => {
    pm.expect(order.items[0].milk).to.eql("oat");
});

pm.environment.set("order_id", order.id);
"#;

fn collection() -> Collection {
    let ok = "pm.test(\"Status is 200\", () => {\n    pm.response.to.have.status(200);\n});\n";
    let mut c = Collection::new("Coffee shop");
    let mut menu = Folder::new("Menu");
    let mut drinks = request("List drinks", "GET", "/drinks?sort=popular", ok);
    drinks.params = vec![Param::new("sort", "popular")];
    let one = request("One drink", "GET", "/drinks/3", ok);
    menu.items = [drinks, one].map(|r| Item::Request(Box::new(r))).into();
    let mut order = request("Create an order", "POST", "/orders", CHECKS);
    order.body = Body::Raw { text: ORDER.into(), lang: RawLang::Json };
    order.headers = vec![Param::new("Authorization", "Bearer {{token}}")];
    let mut orders = Folder::new("Orders");
    orders.items = [
        order,
        request("Is it ready?", "GET", "/orders/{{order_id}}", ok),
        request("Change the milk", "PATCH", "/orders/{{order_id}}", ok),
        request("Cancel it", "DELETE", "/orders/{{order_id}}", ""),
    ]
    .map(|r| Item::Request(Box::new(r)))
    .into();
    let till = request("Print the receipt", "GET", "/till", ok);
    let printer = Request { name: "Ping the printer".into(), ..Request::telnet() };
    c.root.items = vec![
        Item::Folder(menu),
        Item::Folder(orders),
        Item::Request(Box::new(till)),
        Item::Request(Box::new(printer)),
    ];
    c
}

/// Two logs of the shop, written while someone watches.
fn logs(dir: &Path) -> Vec<LogSource> {
    let paths = ["orders", "payments"].map(|name| dir.join(format!("{name}.log")));
    let sources = paths.each_ref().map(|p| {
        std::fs::write(p, "").unwrap();
        let name = p.file_stem().unwrap().to_string_lossy().into_owned();
        let kind = LogKind::Local { path: p.to_string_lossy().into_owned(), pattern: String::new() };
        LogSource { id: new_id(), name, kind }
    });
    std::thread::spawn(move || {
        for i in 0u64.. {
            let id = 1000 + i;
            let (file, text) = match i % 9 {
                0 => (1, format!("INFO  charge accepted order={id} amount=6.70 currency=EUR")),
                1 => (0, format!("INFO  POST /orders 201 in {} ms order={id}", 12 + i % 7)),
                2 => (0, format!("DEBUG cache hit key=\"drinks:popular\" age={}s", i % 60)),
                3 => (1, format!("ERROR the till did not answer order={id} after 3 tries")),
                4 => (1, format!("INFO  retry worked order={id} attempt=4")),
                5 => (0, format!("WARN  oat milk is running low left={}", 90 - i % 80)),
                6 => (0, format!("INFO  GET /orders/{id} 200 in {} ms", 5 + i % 7)),
                7 => (1, format!("INFO  {{\"event\":\"receipt\",\"order\":{id},\"printed\":true}}")),
                _ => (0, format!("INFO  POST /orders 201 in {} ms order={id}", 11 + i % 5)),
            };
            let now = chrono::Local::now().format("%H:%M:%S%.3f");
            let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(&paths[file]) else { return };
            let _ = writeln!(f, "{now} {text}");
            std::thread::sleep(Duration::from_millis(420));
        }
    });
    sources.into()
}
#[derive(Clone)]
struct Camera {
    window: AnyWindowHandle,
    to: PathBuf,
}

impl Camera {
    async fn act(&self, cx: &mut AsyncApp, ms: u64, f: impl FnOnce(&mut Window, &mut App)) {
        self.window
            .update(cx, |_, w, cx| {
                w.render_frame(cx);
                f(w, cx);
            })
            .unwrap();
        // Let what it started come in: answers, colours, the next frames.
        for _ in 0..ms.div_ceil(50) {
            cx.background_executor().timer(Duration::from_millis(50)).await;
            self.window.update(cx, |_, w, cx| w.render_frame(cx)).unwrap();
        }
    }

    async fn go(&self, cx: &mut AsyncApp, g: Go) {
        self.act(cx, 400, |_, cx| state(cx).update(cx, |s, cx| s.go(g, cx))).await;
    }

    async fn set(&self, cx: &mut AsyncApp, f: impl FnOnce(&mut Settings)) {
        self.act(cx, 300, |_, cx| state(cx).update(cx, |s, cx| s.edit_settings(cx, f))).await;
    }

    async fn click(&self, cx: &mut AsyncApp, ms: u64, at: impl FnOnce(&Window) -> Point<Pixels>) {
        self.act(cx, ms, |w, cx| {
            let at = at(w);
            w.pointer_move(at, None, cx);
            w.pointer_down(at, MouseButton::Left, cx);
            w.pointer_up(at, MouseButton::Left, cx);
            w.pointer_move(point(px(700.), px(858.)), None, cx);
        })
        .await
    }

    async fn button(&self, cx: &mut AsyncApp, ms: u64, label: &str) {
        self.click(cx, ms, |w| w.find_all_by_label(label).last().unwrap().bounds().center()).await
    }

    /// Draw it once more and keep it.
    fn shoot(&self, cx: &mut AsyncApp, name: &str) {
        let to = self.to.join(format!("{name}.png"));
        self.window
            .update(cx, |_, w, cx| {
                w.render_frame(cx);
                let picture = w.render_to_image().unwrap();
                println!("{name}: {}x{}", picture.width(), picture.height());
                picture.save(to).unwrap();
                if std::env::var("API_ER_SPOTS").is_ok() {
                    for e in w.elements() {
                        println!("  {:?} {:?} {:?}", e.path().last(), e.label(), e.bounds());
                    }
                }
            })
            .unwrap();
    }
}

fn find(cx: &mut AsyncApp, name: &str) -> Go {
    fn look(items: &[Item], name: &str) -> Option<Request> {
        items.iter().find_map(|i| match i {
            Item::Request(r) => (r.name == name).then(|| (**r).clone()),
            Item::Folder(f) => look(&f.items, name),
        })
    }
    cx.update(|cx| Go::Request(Box::new(look(&state(cx).read(cx).collections[0].root.items, name).unwrap())))
}

async fn album(c: Camera, cx: &mut AsyncApp) {
    let drinks = find(cx, "List drinks");
    c.go(cx, drinks).await;
    c.act(cx, 600, |w, cx| w.press("ctrl-enter", cx)).await;
    let order = find(cx, "Create an order");
    c.go(cx, order).await;
    c.act(cx, 800, |w, cx| w.press("ctrl-enter", cx)).await;
    let orders = cx.update(|cx| {
        let c = &state(cx).read(cx).collections[0];
        c.root.items.iter().find_map(|i| {
            if let Item::Folder(f) = i { (f.name == "Orders").then(|| f.id.clone()) } else { None }
        })
    });
    for (look, end) in [(Look::Light, ""), (Look::Dark, "-dark")] {
        c.set(cx, |s| s.look = look).await;
        let order = find(cx, "Create an order");
        c.go(cx, order).await;
        c.shoot(cx, &format!("request{end}"));
        c.go(cx, Go::Runner(orders.clone())).await;
        if look == Look::Light {
            c.click(cx, 200, |_| point(px(462.), px(113.))).await;
            c.button(cx, 11_500, "Start").await;
        }
        // More room for the numbers and charts.
        c.set(cx, |s| s.sidebar_open = false).await;
        c.shoot(cx, &format!("load{end}"));
        c.set(cx, |s| s.sidebar_open = true).await;
        c.go(cx, Go::Logs).await;
        // With the logs in the left panel.
        c.click(cx, 200, |w| w.find("Logs").bounds().center()).await;
        c.act(cx, 9000, |_, _| ()).await;
        c.shoot(cx, &format!("logs{end}"));
        c.click(cx, 200, |w| w.find("Requests").bounds().center()).await;
    }
}
fn prepare(sources: Vec<LogSource>, cx: &mut App) {
    state(cx).update(cx, |s, cx| {
        let mut local = Environment::new("Local");
        local.vars = vec![
            Var::new("host", format!("http://localhost:{PORT}")),
            Var::new("customer", "Ada"),
            Var { secret: true, ..Var::new("token", "a-secret") },
            Var::new("order_id", "1042"),
        ];
        let id = local.id.clone();
        for e in [local, Environment::new("Staging"), Environment::new("Production")] {
            s.save_environment(e, cx);
        }
        s.edit_settings(cx, |s| {
            s.active_env = Some(id);
            s.onboarded = true;
            s.animations = false;
            s.look = Look::Light;
            s.mode = Mode::Power;
            s.tools = Tools::preset(Mode::Power);
        });
        let c = collection();
        s.expanded.insert(c.root.id.clone());
        for i in &c.root.items {
            if let Item::Folder(f) = i {
                s.expanded.insert(f.id.clone());
            }
        }
        s.add_collection(c, cx);
        let set =
            |name: &str, logs: &[LogSource]| LogSet { id: new_id(), name: name.into(), logs: logs.to_vec() };
        s.save_log_set(set("Payments that failed", &sources[1..]), cx);
        s.save_log_set(set("Morning rush", &sources), cx);
        let chip = |text: &str, how: Use, hue: Option<usize>| {
            let mut t = Term::typed(text, how).unwrap();
            t.hue = hue;
            Chip::from(&t)
        };
        let chips = vec![
            chip("order=", Use::Mark, None),
            chip("did not answer", Use::Mark, Some(4)),
            chip("cache hit", Use::Hide, None),
        ];
        s.save_log_look(LOGS_TAB, api_er_core::logs::Look { chips, ..Default::default() }, cx);
        s.save_logs(sources, cx);
    });
}

// The window toolkit has a `test` of its own.
#[core::prelude::v1::test]
#[ignore]
fn take_the_pictures() {
    let usual = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap().join("target/pictures");
    let to = std::env::var("API_ER_PICTURES").map(PathBuf::from).unwrap_or(usual);
    std::fs::create_dir_all(&to).unwrap();
    let dir = std::env::temp_dir().join(format!("api-er-pictures-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = Store::open(&dir).unwrap();
    let sources = logs(&dir);
    shop();
    gpui_kit::application().with_assets(crate::Assets).run(move |cx| {
        gpui_kit::init(cx);
        cx.set_text_rendering_mode(TextRenderingMode::Grayscale);
        cx.text_system().add_fonts(crate::FONTS.map(|f| crate::unsnapped(f).into()).to_vec()).unwrap();
        state::init(store, cx);
        suggest::init(cx);
        shell::bind_keys(cx);
        prepare(sources, cx);
        let inside = size(px(SIZE.0), px(SIZE.1));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, inside, cx)),
            show: false,
            focus: false,
            ..gpui_kit::component::TitleBar::window_options()
        };
        let window = cx.open_window(options, |window, cx| {
            let shell = cx.new(|cx| shell::Shell::new(window, cx));
            cx.new(|cx| Root::new(shell, window, cx).bg(transparent_black()))
        });
        cx.spawn(async move |cx| {
            let window = window.await.unwrap().into();
            let c = Camera { window, to };
            // Unseen, it draws at another size than asked for: cut the picture to that.
            c.act(cx, 300, |w, _| crate::tray::fit(w, w.viewport_size())).await;
            album(c, cx).await;
            let _ = std::fs::remove_dir_all(dir);
            std::process::exit(0);
        })
        .detach();
    });
}
