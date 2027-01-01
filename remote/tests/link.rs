//! Two real endpoints on this machine, without relays, against a fake terminal host.
use iroh::{Endpoint, EndpointAddr, RelayMode, SecretKey, endpoint::presets};
use nix::port::net::UnixListener;
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use wyss_remote::{LINK, PAIR, client::Client, daemon::{self, Daemon}, decode_code, store::Store};

type Seen = Arc<Mutex<Vec<(String, Value)>>>;

struct Rig {
    daemon: Arc<Daemon>,
    addr: EndpointAddr,
    seen: Seen,
    size: Arc<Mutex<Value>>,
    activity: Arc<Mutex<Value>>,
    dir: PathBuf,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn endpoint() -> Endpoint {
    with_key(SecretKey::generate()).await
}

async fn with_key(key: SecretKey) -> Endpoint {
    Endpoint::builder(presets::Minimal)
        .secret_key(key)
        .alpns(vec![LINK.to_vec(), PAIR.to_vec()])
        .relay_mode(RelayMode::Disabled)
        .bind().await.unwrap()
}

fn host(path: PathBuf, seen: Seen, size: Arc<Mutex<Value>>, activity: Arc<Mutex<Value>>) {
    let listener = UnixListener::bind(path).unwrap();
    loop {
        let (mut s, _) = listener.accept().unwrap();
        let mut length = [0; 4];
        s.read_exact(&mut length).unwrap();
        let mut body = vec![0; u32::from_be_bytes(length) as usize];
        s.read_exact(&mut body).unwrap();
        let request: Value = serde_json::from_slice(&body).unwrap();
        let (op, params) = (request["op"].as_str().unwrap().to_owned(), request["params"].clone());
        let ok = match op.as_str() {
            "term_status" => json!({"size": *size.lock().unwrap()}),
            "term_resize" => {
                *size.lock().unwrap() = params["size"].clone();
                json!({"size": params["size"]})
            }
            "term_read" => json!({"data": [104, 105], "next": 2}),
            "native_activity" => activity.lock().unwrap().clone(),
            _ => json!(op),
        };
        seen.lock().unwrap().push((op, params));
        let answer = json!({"ok": ok}).to_string();
        s.write_all(&(answer.len() as u32).to_be_bytes()).unwrap();
        s.write_all(answer.as_bytes()).unwrap();
    }
}

async fn rig() -> Rig {
    let base = std::env::var_os("WYSS_TEST_SCRATCH").map_or_else(std::env::temp_dir, PathBuf::from);
    let dir = base.join(format!("wr-{}", &SecretKey::generate().public().to_string()[..12]));
    let store = Store::open(dir.clone()).unwrap();
    let mut state = store.state().unwrap();
    assert!(!state.enabled, "access is off until the owner turns it on");
    state.enabled = true;
    store.save(&state).unwrap();
    let activity = Arc::new(Mutex::new(json!({"sessions": []})));
    let (seen, size) = (Seen::default(), Arc::new(Mutex::new(json!({"rows": 50, "cols": 200}))));
    let fake = (dir.join("host.sock"), seen.clone(), size.clone(), activity.clone());
    std::thread::spawn(move || host(fake.0, fake.1, fake.2, fake.3));
    let ep = endpoint().await;
    let addr = ep.addr();
    std::fs::create_dir(dir.join("bin")).unwrap();
    let daemon = Daemon::new(ep, store, dir.join("host.sock"), dir.join("bin/console")).unwrap();
    let control = daemon::control(&dir.join("remote.sock")).unwrap();
    let run = daemon.clone();
    tokio::spawn(async move { run.run(control).await });
    Rig { daemon, addr, seen, size, activity, dir }
}

impl Rig {
    /// The relay is off here, so the code is made without waiting for it.
    fn code(&self) -> [u8; 32] {
        decode_code(&self.daemon.show_code().unwrap()).unwrap().1
    }

    async fn status(&self) -> Value {
        self.daemon.command("status", "").await.unwrap()
    }

    async fn answer(&self, op: &str) {
        for _ in 0..100 {
            if let Some(id) = self.status().await["waiting"]["id"].as_str() {
                self.daemon.command(op, id).await.unwrap();
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("nobody waiting");
    }

    async fn linked(&self) -> Client {
        let phone = Client::new(endpoint().await);
        let secret = self.code();
        let (paired, ()) = tokio::join!(phone.pair(self.addr.clone(), &secret, "Moto"), self.answer("accept"));
        assert_eq!(paired["ok"]["id"], json!(self.addr.id.to_string()));
        phone
    }
}

fn code_of(v: &Value) -> &str {
    v["err"]["code"].as_str().unwrap_or("")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_phone_that_is_not_linked_reaches_nothing() {
    let rig = rig().await;
    let phone = Client::new(endpoint().await);
    assert_eq!(code_of(&phone.call(rig.addr.clone(), "term_list", json!({})).await), "not_linked");
    // Without a code on screen, pairing is refused too.
    assert_eq!(code_of(&phone.pair(rig.addr.clone(), &[0; 32], "x").await), "code_refused");
    assert!(rig.seen.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_linked_phone_uses_the_closed_list_and_nothing_else() {
    let rig = rig().await;
    let phone = rig.linked().await;
    assert_eq!(phone.call(rig.addr.clone(), "term_list", json!({})).await["ok"], "term_list");
    assert_eq!(phone.call(rig.addr.clone(), "term_read", json!({"terminal_id": "t", "from": 0})).await["ok"]["data"], "aGk=");
    for op in ["shutdown", "native_start", "native_stop", "native_profile", "remove", "pair", "accept", ""] {
        assert_eq!(code_of(&phone.call(rig.addr.clone(), op, json!({})).await), "not_allowed", "{op}");
    }
    assert!(rig.seen.lock().unwrap().iter().all(|(op, _)| daemon::allowed(op)));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_code_serves_once_and_five_failures_void_it() {
    let rig = rig().await;
    let phone = rig.linked().await;
    let other = Client::new(endpoint().await);
    let secret = rig.code();
    let (refused, ()) = tokio::join!(other.pair(rig.addr.clone(), &secret, "x"), rig.answer("reject"));
    assert_eq!(code_of(&refused), "code_refused");
    assert_eq!(code_of(&other.pair(rig.addr.clone(), &secret, "x").await), "code_refused");
    assert!(rig.status().await["seconds"].is_null(), "a rejected code is spent");

    let secret = rig.code();
    for _ in 0..4 {
        assert_eq!(code_of(&other.pair(rig.addr.clone(), &[9; 32], "x").await), "code_refused");
    }
    assert!(rig.status().await["seconds"].is_number());
    assert_eq!(code_of(&other.pair(rig.addr.clone(), &[9; 32], "x").await), "code_refused");
    assert!(rig.status().await["seconds"].is_null());
    assert_eq!(code_of(&other.pair(rig.addr.clone(), &secret, "x").await), "code_refused");
    assert_eq!(rig.status().await["phones"].as_array().unwrap().len(), 1);
    assert_eq!(phone.call(rig.addr.clone(), "term_list", json!({})).await["ok"], "term_list");
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_a_phone_cuts_it_off_and_gives_the_size_back() {
    let rig = rig().await;
    let phone = rig.linked().await;
    let small = json!({"rows": 30, "cols": 45});
    phone.call(rig.addr.clone(), "term_resize", json!({"terminal_id": "t", "size": small})).await;
    assert_eq!(*rig.size.lock().unwrap(), small);
    let id = rig.status().await["phones"][0]["id"].as_str().unwrap().to_owned();
    rig.daemon.command("remove", &id).await.unwrap();
    assert_eq!(code_of(&phone.call(rig.addr.clone(), "term_write", json!({"terminal_id": "t", "data": [1]})).await), "not_linked");
    assert!(!rig.seen.lock().unwrap().iter().any(|(op, _)| op == "term_write"));
    for _ in 0..100 {
        if rig.size.lock().unwrap()["cols"] == 200 { return; }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the size stayed at the phone's");
}

#[tokio::test(flavor = "multi_thread")]
async fn leaving_gives_the_size_back_unless_the_computer_took_it() {
    let rig = rig().await;
    let phone = rig.linked().await;
    let target = json!({"terminal_id": "t"});
    for cols in [45, 60] {
        phone.call(rig.addr.clone(), "term_resize", json!({"terminal_id": "t", "size": {"rows": 30, "cols": cols}})).await;
    }
    phone.call(rig.addr.clone(), "leave", target.clone()).await;
    assert_eq!(rig.size.lock().unwrap()["cols"], 200, "two phone sizes still give back the computer's");
    phone.call(rig.addr.clone(), "term_resize", json!({"terminal_id": "t", "size": {"rows": 30, "cols": 45}})).await;
    *rig.size.lock().unwrap() = json!({"rows": 20, "cols": 90});
    phone.call(rig.addr.clone(), "leave", target).await;
    assert_eq!(rig.size.lock().unwrap()["cols"], 90);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_oversized_request_never_reaches_the_host() {
    let rig = rig().await;
    let phone = rig.linked().await;
    let answer = phone.call(rig.addr.clone(), "term_write", json!({"terminal_id": "t", "data": "x".repeat(70_000)})).await;
    assert!(!code_of(&answer).is_empty());
    assert!(rig.seen.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn turning_access_off_ends_everything_and_a_damaged_list_lets_nobody_in() {
    let rig = rig().await;
    let phone = rig.linked().await;
    phone.call(rig.addr.clone(), "term_list", json!({})).await;
    rig.daemon.command("off", "").await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let answer = tokio::time::timeout(Duration::from_secs(25), phone.call(rig.addr.clone(), "term_list", json!({}))).await.unwrap();
    assert!(!code_of(&answer).is_empty());
    let store = Store::open(rig.dir.clone()).unwrap();
    assert!(!store.state().unwrap().enabled);
    std::fs::write(store.path("state.json"), "{").unwrap();
    assert!(store.state().is_err());
}

#[cfg(unix)] // its console is a shell script
#[tokio::test(flavor = "multi_thread")]
async fn a_new_terminal_takes_only_a_size_and_launches_go_through_the_window_program() {
    use std::os::unix::fs::PermissionsExt;
    let rig = rig().await;
    let phone = rig.linked().await;
    phone.call(rig.addr.clone(), "term_create", json!({"size": {"rows": 24, "cols": 80}, "cwd": "/etc", "title": "x"})).await;
    assert_eq!(rig.seen.lock().unwrap().last().unwrap(), &("term_create".into(), json!({"size": {"rows": 24, "cols": 80}})));
    let console = rig.dir.join("bin/console");
    std::fs::write(&console, "#!/bin/sh\nprintf '{\"ok\":\"%s|%s|%s|%s|%s\"}' \"$#\" \"$1\" \"$2\" \"$3\" \"$4\"\n").unwrap();
    std::fs::set_permissions(&console, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(phone.call(rig.addr.clone(), "launches", json!({})).await["ok"], "2|remote|launches||");
    // The id is one argument, whatever it carries.
    assert_eq!(phone.call(rig.addr.clone(), "launch", json!({"id": "a; rm -rf x"})).await["ok"], "3|remote|launch|a; rm -rf x|");
    assert_eq!(phone.call(rig.addr.clone(), "launch", json!({"id": "a", "root": "/h/b c"})).await["ok"], "4|remote|launch|a|/h/b c");
    assert_eq!(code_of(&phone.call(rig.addr.clone(), "launch", json!({"id": "a", "root": 3})).await), "bad_request");
    assert_eq!(code_of(&phone.call(rig.addr.clone(), "launch", json!({})).await), "bad_request");
    for op in ["projects", "arsenal", "presets", "settings"] {
        assert_eq!(phone.call(rig.addr.clone(), op, json!({"id": "x"})).await["ok"], format!("2|remote|{op}||"));
    }
    for op in ["project", "sheet"] {
        assert_eq!(phone.call(rig.addr.clone(), op, json!({"id": "a; rm -rf x"})).await["ok"], format!("3|remote|{op}|a; rm -rf x|"));
        assert_eq!(code_of(&phone.call(rig.addr.clone(), op, json!({})).await), "bad_request");
        assert_eq!(code_of(&phone.call(rig.addr.clone(), op, json!({"id": "x", "name": "y"})).await), "bad_request");
    }
    assert_eq!(phone.call(rig.addr.clone(), "chapter", json!({"id": "a", "name": "risks"})).await["ok"], "4|remote|chapter|a|risks");
    assert_eq!(code_of(&phone.call(rig.addr.clone(), "chapter", json!({"id": "a"})).await), "bad_request");
    assert_eq!(phone.call(rig.addr.clone(), "setting", json!({"name": "theme", "value": "nord"})).await["ok"], "4|remote|setting|theme|nord");
    assert_eq!(code_of(&phone.call(rig.addr.clone(), "setting", json!({"name": "font", "value": 3})).await), "bad_request");
    // One over the limit is said, and the link goes on.
    std::fs::write(&console, "#!/bin/sh\nprintf '{\"ok\":\"'\nhead -c 1100000 /dev/zero | tr '\\0' a\nprintf '\"}'\n").unwrap();
    assert_eq!(code_of(&phone.call(rig.addr.clone(), "sheet", json!({"id": "a"})).await), "too_big");
    assert_eq!(phone.call(rig.addr.clone(), "term_list", json!({})).await["ok"], "term_list");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_second_key_only_hears_the_news_and_goes_with_its_phone() {
    let rig = rig().await;
    let phone = rig.linked().await;
    let ep = endpoint().await;
    let id = ep.id().to_string();
    let watcher = Client::new(ep);
    assert_eq!(code_of(&watcher.call(rig.addr.clone(), "watch", json!({})).await), "not_linked");
    let own = rig.status().await["phones"][0]["id"].clone();
    assert_eq!(code_of(&phone.call(rig.addr.clone(), "watcher", json!({"id": own})).await), "bad_request");
    assert_eq!(phone.call(rig.addr.clone(), "watcher", json!({"id": id})).await, json!({"ok": null}));
    for op in ["term_list", "term_write", "term_create", "launch", "watcher", "hello", "native_activity", "projects", "chapter", "arsenal", "sheet", "presets", "settings", "setting", "send", "voice"] {
        assert_eq!(code_of(&watcher.call(rig.addr.clone(), op, json!({"id": null})).await), "not_allowed", "{op}");
    }
    // Quiet until something happens; Claude's signal is in the turn and Codex's beside it.
    let waiting = watcher.call(rig.addr.clone(), "watch", json!({"known": []}));
    let change = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        *rig.activity.lock().unwrap() = json!({"sessions": [
            {"terminal_id": "a", "turn": {"id": 7, "signal": "question"}, "signal": null},
            {"terminal_id": "b", "turn": null, "signal": "done"},
            {"terminal_id": "c", "turn": {"id": 1, "signal": "working"}, "signal": null},
        ]});
    };
    let (news, ()) = tokio::join!(waiting, change);
    let keys: Vec<&str> = news["ok"]["items"].as_array().unwrap().iter().map(|i| i["key"].as_str().unwrap()).collect();
    assert_eq!(keys, ["a:waiting:7", "b:done:null"]);
    let id = own.as_str().unwrap();
    rig.daemon.command("remove", id).await.unwrap();
    assert_eq!(code_of(&watcher.call(rig.addr.clone(), "watch", json!({})).await), "not_linked");
}

#[cfg(unix)] // its console is a shell script
#[tokio::test(flavor = "multi_thread")]
async fn only_one_launch_runs_at_a_time_and_none_waits_in_line() {
    use std::os::unix::fs::PermissionsExt;
    let rig = rig().await;
    let phone = rig.linked().await;
    let console = rig.dir.join("bin/console");
    std::fs::write(&console, "#!/bin/sh\necho \"$3\" >> \"${0%/*}/../ran\"\nsleep 2\necho '{\"ok\":null}'\n").unwrap();
    std::fs::set_permissions(&console, std::fs::Permissions::from_mode(0o700)).unwrap();
    let id = rig.status().await["phones"][0]["id"].as_str().unwrap().to_owned();
    let first = phone.call(rig.addr.clone(), "launch", json!({"id": "one"}));
    let second = async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        phone.call(rig.addr.clone(), "launch", json!({"id": "two"})).await
    };
    let remove = async {
        tokio::time::sleep(Duration::from_millis(1000)).await;
        rig.daemon.command("remove", &id).await.unwrap();
    };
    let (_, second, ()) = tokio::join!(first, second, remove);
    assert_eq!(code_of(&second), "busy");
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(std::fs::read_to_string(rig.dir.join("ran")).unwrap(), "one\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_second_key_holds_one_connection() {
    let rig = rig().await;
    let phone = rig.linked().await;
    let key = SecretKey::generate();
    phone.call(rig.addr.clone(), "watcher", json!({"id": key.public().to_string()})).await;
    let known = json!({"known": []});
    let (old, new) = (Client::new(with_key(key.clone()).await), Client::new(with_key(key).await));
    let waiting = async { tokio::time::timeout(Duration::from_secs(6), old.call(rig.addr.clone(), "watch", known.clone())).await };
    let other = async {
        tokio::time::sleep(Duration::from_millis(700)).await;
        let _ = tokio::time::timeout(Duration::from_secs(1), new.call(rig.addr.clone(), "watch", known.clone())).await;
    };
    let (old, ()) = tokio::join!(waiting, other);
    assert!(old.is_ok(), "the older connection is let go");
}

/// On one thread nothing else runs between the owner's answer and the question after it.
#[tokio::test]
async fn an_answered_code_is_spent_at_once() {
    for op in ["accept", "reject"] {
        let rig = rig().await;
        let phone = Client::new(endpoint().await);
        let secret = rig.code();
        let answer = async {
            rig.answer(op).await;
            rig.status().await["seconds"].clone()
        };
        let (_, left) = tokio::join!(phone.pair(rig.addr.clone(), &secret, "x"), answer);
        assert!(left.is_null(), "{op}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_key_cannot_be_linked_as_a_phone() {
    let rig = rig().await;
    let phone = rig.linked().await;
    let key = SecretKey::generate();
    phone.call(rig.addr.clone(), "watcher", json!({"id": key.public().to_string()})).await;
    let watcher = Client::new(with_key(key).await);
    let secret = rig.code();
    let (paired, ()) = tokio::join!(watcher.pair(rig.addr.clone(), &secret, "x"), rig.answer("accept"));
    assert_eq!(code_of(&paired), "code_refused");
    assert_eq!(rig.status().await["phones"].as_array().unwrap().len(), 1);
}

#[cfg(unix)] // its console is a shell script
#[tokio::test(flavor = "multi_thread")]
async fn a_launch_or_a_setting_under_way_stops_when_its_phone_is_removed() {
    use std::os::unix::fs::PermissionsExt;
    for (op, params) in [("launch", json!({"id": "one"})), ("setting", json!({"name": "theme", "value": "nord"}))] {
        let rig = rig().await;
        let phone = rig.linked().await;
        let console = rig.dir.join("bin/console");
        std::fs::write(&console, "#!/bin/sh\ntouch \"${0%/*}/../began\"\nsleep 1\ntouch \"${0%/*}/../opened\"\n").unwrap();
        std::fs::set_permissions(&console, std::fs::Permissions::from_mode(0o700)).unwrap();
        let id = rig.status().await["phones"][0]["id"].as_str().unwrap().to_owned();
        let remove = async {
            while !rig.dir.join("began").exists() { tokio::time::sleep(Duration::from_millis(10)).await; }
            rig.daemon.command("remove", &id).await.unwrap();
        };
        tokio::join!(phone.call(rig.addr.clone(), op, params), remove);
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert!(!rig.dir.join("opened").exists(), "{op}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn strangers_who_say_nothing_do_not_keep_a_phone_out() {
    let rig = rig().await;
    let phone = rig.linked().await;
    let stranger = endpoint().await;
    let mut idle = Vec::new();
    for _ in 0..32 { idle.push(stranger.connect(rig.addr.clone(), PAIR).await.unwrap()); }
    let other = Client::new(endpoint().await);
    assert_eq!(code_of(&other.call(rig.addr.clone(), "term_list", json!({})).await), "not_linked", "it is answered, not turned away");
    assert_eq!(phone.call(rig.addr.clone(), "term_list", json!({})).await["ok"], "term_list");
    tokio::time::timeout(Duration::from_secs(2), idle[0].closed()).await.expect("nobody waits for a code that is not there");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_photo_arrives_in_pieces_and_the_phone_never_says_where() {
    let rig = rig().await;
    let phone = rig.linked().await;
    let ask = async |op: &str, params: Value| phone.call(rig.addr.clone(), op, params).await;
    let photo: Vec<u8> = (0..100_000u32).map(|n| (n % 251) as u8).collect();
    let (mut id, mut path, mut from) = (Value::Null, String::new(), 0);
    // The size of the pieces of the app: they have to fit in a request.
    for piece in photo.chunks(45_000) {
        let data = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, piece);
        let sent = ask("send", json!({"kind": "photo", "id": id, "from": from, "data": data, "path": "/tmp/x", "name": "x.sh"})).await;
        id = sent["ok"]["id"].clone();
        path = sent["ok"]["path"].as_str().unwrap().to_owned();
        from += piece.len();
    }
    assert!(path.starts_with(rig.dir.join("inbox").to_str().unwrap()) && path.ends_with(".jpg"));
    assert!(std::fs::read(&path).unwrap() == photo);
    #[cfg(unix)]
    assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&path).unwrap().permissions()) & 0o777, 0o600);
    let sent = ask("send", json!({"kind": "file", "from": 0, "data": "eA==", "name": "../lista 1.csv"})).await;
    assert!(sent["ok"]["path"].as_str().unwrap().ends_with("-_lista_1.csv"), "{sent}");
    for bad in [json!({}), json!({"kind": "photo", "id": 7, "from": 0, "data": "eA=="}), json!({"kind": "photo", "id": "../key", "from": 0, "data": "eA=="}), json!({"kind": "photo", "from": 0, "data": "?"}), json!({"kind": "photo", "from": -1, "data": "eA=="})] {
        assert_eq!(code_of(&ask("send", bad.clone()).await), "bad_request", "{bad}");
    }
    for bad in [json!({}), json!({"id": "../key"}), json!({"id": id})] {
        assert_eq!(code_of(&ask("voice", bad.clone()).await), "bad_request", "{bad}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_linked_phone_takes_the_app_whole_and_nobody_else_does() {
    let rig = rig().await;
    let (key, second) = (SecretKey::generate(), SecretKey::generate());
    let phone = Client::new(with_key(key).await);
    let secret = rig.code();
    tokio::join!(phone.pair(rig.addr.clone(), &secret, "Moto"), rig.answer("accept"));
    let ask = async |client: &Client, op: &str, params: Value| client.call(rig.addr.clone(), op, params).await;
    assert_eq!(ask(&phone, "app", json!({})).await, json!({"ok": null}), "nothing installed, nothing offered");
    assert_eq!(code_of(&ask(&phone, "app_read", json!({"from": 0})).await), "bad_request");

    let apk: Vec<u8> = (0..300_000u32).map(|n| (n % 251) as u8).collect();
    std::fs::create_dir(rig.dir.join("app")).unwrap();
    std::fs::write(rig.dir.join("app/wyss-console.apk"), &apk).unwrap();
    std::fs::write(rig.dir.join("app/version"), "7\n").unwrap();
    assert_eq!(ask(&phone, "app", json!({})).await, json!({"ok": {"code": 7, "size": apk.len()}}));
    let mut got = Vec::new();
    while got.len() < apk.len() {
        let piece = ask(&phone, "app_read", json!({"from": got.len(), "path": "/etc/passwd"})).await;
        got.extend(base64::Engine::decode(&base64::engine::general_purpose::STANDARD, piece["ok"].as_str().unwrap()).unwrap());
    }
    assert!(got == apk);
    for from in [json!(apk.len()), json!(u64::MAX), json!(-1), json!("0"), Value::Null] {
        assert_eq!(code_of(&ask(&phone, "app_read", json!({"from": from})).await), "bad_request");
    }

    assert_eq!(ask(&phone, "watcher", json!({"id": second.public().to_string()})).await, json!({"ok": null}));
    let (watcher, stranger) = (Client::new(with_key(second).await), Client::new(endpoint().await));
    for op in ["app", "app_read"] {
        assert_eq!(code_of(&ask(&watcher, op, json!({"from": 0})).await), "not_allowed");
        assert_eq!(code_of(&ask(&stranger, op, json!({"from": 0})).await), "not_linked");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_computer_that_answers_nonsense_to_the_pairing_does_not_break_the_phone() {
    for nonsense in ["{\"ok\":\"x\"}", "{\"ok\":[1]}", "{\"ok\":7}", "[]", "null", "{}"] {
        let computer = endpoint().await;
        let addr = computer.addr();
        let serve = async {
            let c = computer.accept().await.unwrap().await.unwrap();
            let (mut send, mut recv) = c.accept_bi().await.unwrap();
            recv.read_to_end(1024).await.unwrap();
            send.write_all(nonsense.as_bytes()).await.unwrap();
            send.finish().unwrap();
            c.closed().await;
        };
        let phone = Client::new(endpoint().await);
        let (paired, ()) = tokio::join!(phone.pair(addr, &[0; 32], "Moto"), serve);
        assert_eq!(code_of(&paired), "code_refused", "{nonsense}");
    }
}
