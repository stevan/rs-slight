//! net/fetch, against a server on this machine. Nothing here leaves it, so
//! TLS and proxies are not covered: see the note in docs/language.md.
#![cfg(feature = "net")]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

use slight::Vm;
use slight_cli::net;

/// A server answering each connection on a thread of its own, once. Gives
/// its address as "http://127.0.0.1:port".
fn server() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (release, held) = channel();
    let held = Arc::new(Mutex::new(held));
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (release, held) = (release.clone(), Arc::clone(&held));
            std::thread::spawn(move || answer(stream, release, held));
        }
    });
    base
}

fn answer(stream: TcpStream, release: Sender<()>, held: Arc<Mutex<Receiver<()>>>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut head = Vec::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
            break;
        }
        head.push(line.trim_end().to_string());
    }
    let Some(first) = head.first() else { return };
    let mut words = first.split(' ');
    let (method, path) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
    let header = |name: &str| {
        head.iter().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name).then(|| value.trim().to_string())
        })
    };
    let mut sent = vec![0; header("content-length").and_then(|n| n.parse().ok()).unwrap_or(0)];
    reader.read_exact(&mut sent).unwrap();
    let reply = |status: &str, extra: &str, body: &[u8]| {
        let mut stream = &stream;
        let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n", body.len());
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(body);
    };
    match path {
        "/hello" => reply("200 OK", "Content-Type: text/plain\r\nX-Two: a\r\nX-Two: b\r\n", "héllo".as_bytes()),
        "/moved" => reply("302 Found", "Location: /hello\r\n", b"over there"),
        "/loop" => reply("302 Found", "Location: /loop\r\n", b"round"),
        "/missing" => reply("404 Not Found", "", b"no such thing"),
        "/echo" => {
            let said = format!("{method} {} {}", header("x-say").unwrap_or_default(), String::from_utf8_lossy(&sent));
            reply("200 OK", "", said.as_bytes())
        }
        "/bytes" => reply("200 OK", "", &[0xff, 0xfe, 0x00]),
        "/long" => reply("200 OK", "", &[b'a'; 5000]),
        // answers only once somebody has asked for /release
        "/hold" => {
            held.lock().unwrap().recv().unwrap();
            reply("200 OK", "", b"held")
        }
        "/release" => {
            release.send(()).unwrap();
            reply("200 OK", "", b"released")
        }
        // never answers: waits for the other end to give up
        "/silent" => {
            let _ = reader.read(&mut [0; 1]);
        }
        _ => reply("500 Oops", "", b""),
    }
}

fn machine() -> Vm {
    let mut vm = Vm::with_prelude();
    vm.out = Box::new(std::io::sink());
    net::install(&mut vm);
    vm
}

/// The value of a program in which `BASE` is the server's address.
fn eval_in(vm: &mut Vm, src: &str) -> String {
    let src = src.replace("BASE", &server());
    let value = vm.eval_named("t", &src).unwrap_or_else(|e| panic!("{e}"));
    vm.show(value)
}

fn eval(src: &str) -> String {
    eval_in(&mut machine(), src)
}

#[test]
fn a_fetch_gives_status_headers_and_body() {
    assert_eq!(
        eval(
            r#"(proc/run (lambda ()
                 (match (net/fetch "BASE/hello")
                   ((status headers body)
                     (list status body (net/header headers "Content-Type") (net/header headers "x-two")
                           (net/header headers "absent"))))))"#
        ),
        r#"(200 "héllo" "text/plain" "a" ())"#
    );
}

#[test]
fn redirects_are_followed_up_to_the_number_asked_for() {
    assert_eq!(
        eval(
            r#"(proc/run (lambda ()
                 (defun brief (answer) (match answer ((status _ body) (list status body))))
                 (list (brief (net/fetch "BASE/moved"))
                       (brief (net/fetch "BASE/moved" (dict/with () :redirects 0)))
                       (brief (net/fetch "BASE/loop" (dict/with () :redirects 3))))))"#
        ),
        r#"((200 "héllo") (302 "over there") (302 "round"))"#
    );
}

#[test]
fn a_status_that_is_not_success_is_still_an_answer() {
    assert_eq!(
        eval(r#"(proc/run (lambda () (match (net/fetch "BASE/missing") ((status _ body) (list status body)))))"#),
        r#"(404 "no such thing")"#
    );
}

#[test]
fn a_method_headers_and_a_body_are_sent() {
    assert_eq!(
        eval(
            r#"(proc/run (lambda ()
                 (caddr (net/fetch "BASE/echo"
                     (dict/with () :method "POST" :headers '(("X-Say" "hi")) :body "the body")))))"#
        ),
        r#""POST hi the body""#
    );
}

#[test]
fn failing_to_get_an_answer_is_raised_in_the_process_that_asked() {
    let dead = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", listener.local_addr().unwrap())
    };
    let out = eval(&format!(
        r#"(proc/run (lambda ()
             (defun kind (thunk) (try (lambda () (thunk) :answered) (lambda (e) (list (car e) (cadr e)))))
             (list (kind (lambda () (net/fetch "BASE/silent" (dict/with () :timeout 50))))
                   (kind (lambda () (net/fetch "BASE/bytes")))
                   (kind (lambda () (net/fetch "BASE/long" (dict/with () :limit 100))))
                   (kind (lambda () (net/fetch "BASE/long" (dict/with () :limit 5000))))
                   (kind (lambda () (net/fetch "{dead}/")))
                   (kind (lambda () (net/fetch "no scheme")))
                   (kind (lambda () (net/fetch 5)))
                   (kind (lambda () (net/fetch "BASE/hello" (dict/with () :headers '(bad))))))))"#
    ));
    assert_eq!(
        out,
        "((error io) (error io) (error io) answered (error io) (error io) (error bad-io-request) (error bad-io-request))"
    );
}

#[test]
fn the_message_names_the_url() {
    let out = eval(r#"(proc/run (lambda () (try (lambda () (net/fetch "BASE/bytes")) caddr)))"#);
    assert!(out.ends_with(r#"/bytes: the body is not UTF-8 text (3 bytes)""#), "{out}");
}

#[test]
fn other_processes_run_while_a_fetch_waits() {
    // /hold is answered only after /release has been asked for, so this
    // ends only if the second fetch goes out while the first is waiting.
    assert_eq!(
        eval(
            r#"(proc/run (lambda ()
                 (let holder (fork (caddr (net/fetch "BASE/hold" (dict/with () :timeout 10000)))))
                 (let released (caddr (net/fetch "BASE/release")))
                 (list (proc/join holder) released)))"#
        ),
        r#"("held" "released")"#
    );
}

#[test]
fn killing_a_process_that_is_fetching_leaves_nothing_pending() {
    assert_eq!(
        eval(
            r#"(proc/run (lambda ()
                 (let fetcher (fork (net/fetch "BASE/silent" (dict/with () :timeout 200))))
                 (proc/yield)
                 (proc/kill fetcher)
                 (io/pending)))"#
        ),
        "0"
    );
}

#[test]
fn fetching_under_gc_stress() {
    let mut vm = machine();
    vm.gc_stress = true;
    assert_eq!(
        eval_in(
            &mut vm,
            r#"(proc/run (lambda ()
                 (let a (fork (net/fetch "BASE/hello")))
                 (let b (fork (net/fetch "BASE/echo" (dict/with () :method "PUT" :body "x"))))
                 (list (caddr (proc/join a)) (caddr (proc/join b)))))"#
        ),
        r#"("héllo" "PUT  x")"#
    );
}
