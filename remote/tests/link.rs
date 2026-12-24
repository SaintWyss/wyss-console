//! Two real endpoints on this machine, without relays, against a fake terminal host.
use iroh::{Endpoint, EndpointAddr, RelayMode, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::UnixListener};
use wyss_remote::{LINK, PAIR, client::Client, daemon::{self, Daemon}, decode_code, store::Store};

type Seen = Arc<Mutex<Vec<(String, Value)>>>;

struct Rig {
    daemon: Arc<Daemon>,
    addr: EndpointAddr,
    seen: Seen,
    size: Arc<Mutex<Value>>,
    dir: PathBuf,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn endpoint() -> Endpoint {
    Endpoint::builder(presets::Minimal)
        .secret_key(SecretKey::generate())
        .alpns(vec![LINK.to_vec(), PAIR.to_vec()])
        .relay_mode(RelayMode::Disabled)
        .bind().await.unwrap()
}

async fn host(path: PathBuf, seen: Seen, size: Arc<Mutex<Value>>) {
    let listener = UnixListener::bind(path).unwrap();
    loop {
        let (mut s, _) = listener.accept().await.unwrap();
        let mut body = vec![0; s.read_u32().await.unwrap() as usize];
        s.read_exact(&mut body).await.unwrap();
        let request: Value = serde_json::from_slice(&body).unwrap();
        let (op, params) = (request["op"].as_str().unwrap().to_owned(), request["params"].clone());
        let ok = match op.as_str() {
            "term_status" => json!({"size": *size.lock().unwrap()}),
            "term_resize" => {
                *size.lock().unwrap() = params["size"].clone();
                json!({"size": params["size"]})
            }
            "term_read" => json!({"data": [104, 105], "next": 2}),
            _ => json!(op),
        };
        seen.lock().unwrap().push((op, params));
        let answer = json!({"ok": ok}).to_string();
        s.write_all(&(answer.len() as u32).to_be_bytes()).await.unwrap();
        s.write_all(answer.as_bytes()).await.unwrap();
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
    let (seen, size) = (Seen::default(), Arc::new(Mutex::new(json!({"rows": 50, "cols": 200}))));
    tokio::spawn(host(dir.join("host.sock"), seen.clone(), size.clone()));
    let ep = endpoint().await;
    let addr = ep.addr();
    let daemon = Daemon::new(ep, store, dir.join("host.sock")).unwrap();
    let control = daemon::control(&dir.join("remote.sock")).unwrap();
    let run = daemon.clone();
    tokio::spawn(async move { run.run(control).await });
    Rig { daemon, addr, seen, size, dir }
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
    for op in ["shutdown", "term_create", "term_close", "native_start", "native_stop", "native_profile", "remove", "pair", "accept", ""] {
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
