//! Private, per-session loopback bridge between WebView2/xterm.js and ConPTY.
use std::{collections::VecDeque, io::{self, Read}, sync::{Arc, Mutex, Condvar, atomic::{AtomicBool, Ordering}, mpsc::{self, SyncSender}}, time::{Duration, Instant}};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

pub const COLS: u16 = 110;
pub const ROWS: u16 = 32;
const LIMIT: usize = 32 * 1024 * 1024;
const CHUNK: usize = 64 * 1024;
const MAX_INPUT: usize = 1024 * 1024;

pub enum Command { Input(Vec<u8>), Resize { cols: u16, rows: u16 } }
#[derive(Default)]
pub struct Output { start: u64, bytes: VecDeque<u8> }
impl Output {
    pub fn append(&mut self, data: &[u8]) {
        self.bytes.extend(data);
        let excess = self.bytes.len().saturating_sub(LIMIT);
        self.bytes.drain(..excess);
        self.start += excess as u64;
    }
    fn chunk(&self, offset: u64) -> Option<Vec<u8>> {
        let index = usize::try_from(offset.checked_sub(self.start)?).ok()?;
        if index > self.bytes.len() { return None; }
        Some(self.bytes.range(index..index.saturating_add(CHUNK).min(self.bytes.len())).copied().collect())
    }
}

/// Wake a single outstanding output request as soon as the PTY produces bytes.
/// The HTTP control loop never waits for output, so input and resize stay live.
#[derive(Default)]
pub struct SharedOutput { data: Mutex<Output>, changed: Condvar }
impl SharedOutput {
    pub fn append(&self, bytes: &[u8]) {
        if let Ok(mut data) = self.data.lock() {
            data.append(bytes);
            self.changed.notify_one();
        }
    }
    fn wait_chunk(&self, offset: u64, stop: &AtomicBool) -> Option<Vec<u8>> {
        let deadline = Instant::now() + Duration::from_millis(250);
        let mut data = self.data.lock().ok()?;
        loop {
            let chunk = data.chunk(offset)?;
            if !chunk.is_empty() || stop.load(Ordering::Acquire) { return Some(chunk); }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() { return Some(chunk); }
            data = self.changed.wait_timeout(data, remaining).ok()?.0;
        }
    }
}

pub struct Bridge { pub url: String, pub session: String, stop: Arc<AtomicBool>, output: Arc<SharedOutput> }
impl Bridge {
    pub fn start(output: Arc<SharedOutput>, sender: SyncSender<Command>) -> io::Result<Self> {
        let server=Server::http("127.0.0.1:0").map_err(|e|io::Error::other(e.to_string()))?;
        let port=server.server_addr().to_ip().ok_or_else(||io::Error::other("Indirizzo terminale non valido"))?.port();
        let mut random=[0u8;32];
        getrandom::fill(&mut random).map_err(|_|io::Error::other("Generazione chiave terminale non riuscita"))?;
        let token=random.iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join("");
        let mut session_bytes=[0u8;16];
        getrandom::fill(&mut session_bytes).map_err(|_|io::Error::other("Generazione ID sessione non riuscita"))?;
        let session_hex=session_bytes.iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join("");
        let session=format!("{}-{}-{}-{}-{}",&session_hex[0..8],&session_hex[8..12],&session_hex[12..16],&session_hex[16..20],&session_hex[20..32]);
        let prefix=format!("/atomic-terminal/{token}/");
        let authority=format!("127.0.0.1:{port}");
        let origin=format!("http://{authority}");
        let url=format!("{origin}{prefix}");
        let stop=Arc::new(AtomicBool::new(false));
        let shutdown=stop.clone();
        let (output_tx, output_rx) = mpsc::sync_channel::<(Request, u64)>(1);
        let output_data = output.clone();
        let output_stop = stop.clone();
        std::thread::Builder::new().name("atomic-terminal-output".into()).spawn(move || {
            while !output_stop.load(Ordering::Acquire) {
                match output_rx.recv_timeout(Duration::from_millis(100)) {
                    Ok((req, offset)) => match output_data.wait_chunk(offset, &output_stop) {
                        Some(data) => respond(req, 200, "application/octet-stream", data),
                        None => reject(req, 409),
                    },
                    Err(mpsc::RecvTimeoutError::Timeout) => (),
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        })?;
        std::thread::Builder::new().name("atomic-terminal-http".into()).spawn(move || {
            while !shutdown.load(Ordering::Acquire) {
                match server.recv_timeout(Duration::from_millis(100)) {
                    Ok(Some(req))=>handle(req,&authority,&origin,&prefix,&output_tx,&sender),
                    Ok(None)=>(), Err(_)=>break,
                }
            }
        })?;
        Ok(Self{url,session,stop,output})
    }
}
impl Drop for Bridge {
    fn drop(&mut self) {
        self.stop.store(true,Ordering::Release);
        self.output.changed.notify_all();
    }
}

fn header(req: &Request, name: &'static str) -> Option<String> {
    req.headers().iter().find(|h|h.field.equiv(name)).map(|h|h.value.as_str().to_owned())
}
fn respond(req: Request, status: u16, mime: &str, body: Vec<u8>) {
    let mut response=Response::from_data(body).with_status_code(StatusCode(status));
    for (name,value) in [
        ("Content-Type",mime), ("Cache-Control","no-store"), ("X-Content-Type-Options","nosniff"),
        ("Referrer-Policy","no-referrer"), ("X-Frame-Options","DENY"),
        ("Content-Security-Policy","default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src 'self'; img-src 'self' data:; font-src 'self' data:; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"),
    ] { response.add_header(Header::from_bytes(name.as_bytes(),value.as_bytes()).unwrap()); }
    let _=req.respond(response);
}
fn reject(req: Request, status: u16){respond(req,status,"text/plain; charset=utf-8",Vec::new());}
fn handle(mut req: Request, authority: &str, origin: &str, prefix: &str, output_tx: &SyncSender<(Request,u64)>, sender: &SyncSender<Command>) {
    if header(&req,"Host").as_deref()!=Some(authority) {return reject(req,403);}
    let path=req.url().to_owned();
    let Some(path)=path.strip_prefix(prefix) else {return reject(req,404);};
    // Never accept cross-origin requests or form submissions to the input API.
    if header(&req,"Origin").is_some_and(|o|o!=origin) {return reject(req,403);}
    if header(&req,"Sec-Fetch-Site").is_some_and(|s|s=="cross-site") {return reject(req,403);}
    match req.method().clone() {
        Method::Get=>{
            let asset:Option<(&str,&[u8])>=match path {
                ""=>Some(("text/html; charset=utf-8",include_bytes!("terminal_web/index.html"))),
                "xterm.mjs"=>Some(("text/javascript; charset=utf-8",include_bytes!("terminal_web/xterm.mjs"))),
                "xterm.css"=>Some(("text/css; charset=utf-8",include_bytes!("terminal_web/xterm.css"))),
                "terminal.mjs"=>Some(("text/javascript; charset=utf-8",include_bytes!("terminal_web/terminal.mjs"))),
                "terminal.css"=>Some(("text/css; charset=utf-8",include_bytes!("terminal_web/terminal.css"))),
                "LICENSE-xterm.txt"=>Some(("text/plain; charset=utf-8",include_bytes!("terminal_web/LICENSE-xterm.txt"))),
                _=>None,
            };
            if let Some((mime,body))=asset{return respond(req,200,mime,body.to_vec());}
            if let Some(offset)=path.strip_prefix("output?offset=").and_then(|s|s.parse::<u64>().ok()) {
                if header(&req,"X-Atomic-Terminal").as_deref()!=Some("1"){return reject(req,403);}
                if let Err(error) = output_tx.try_send((req, offset)) {
                    let (req, _) = match error {
                        mpsc::TrySendError::Full(value) | mpsc::TrySendError::Disconnected(value) => value,
                    };
                    reject(req,503);
                }
                return;
            }
            reject(req,404);
        }
        Method::Post=>{
            if header(&req,"Origin").as_deref()!=Some(origin)||header(&req,"X-Atomic-Terminal").as_deref()!=Some("1") {return reject(req,403);}
            if !matches!(path,"input"|"resize") {return reject(req,404);}
            if req.body_length().is_none_or(|n|n>MAX_INPUT) {return reject(req,413);}
            let mut body=Vec::new();
            if req.as_reader().take((MAX_INPUT+1) as u64).read_to_end(&mut body).is_err()||body.len()>MAX_INPUT {return reject(req,400);}
            let command=if path=="input" {Command::Input(body)} else {
                let Some((cols,rows))=parse_resize(&body) else {return reject(req,400);};
                Command::Resize{cols,rows}
            };
            if sender.try_send(command).is_err(){return reject(req,503);}
            respond(req,200,"text/plain",Vec::new());
        }
        _=>reject(req,405),
    }
}
fn parse_resize(data: &[u8])->Option<(u16,u16)>{
    let (cols,rows)=std::str::from_utf8(data).ok()?.split_once(',')?;
    let (cols,rows)=(cols.parse().ok()?,rows.parse().ok()?);
    if !(2..=512).contains(&cols)||!(1..=256).contains(&rows){return None;}
    Some((cols,rows))
}
#[cfg(test)]
#[test]
fn output_preserves_raw_ansi_and_cursor_offsets(){
    let mut out=Output::default();out.append(b"\x1b[2Jabc");out.append(b"\x1b[H");
    assert_eq!(out.chunk(0).unwrap(),b"\x1b[2Jabc\x1b[H");assert_eq!(out.chunk(7).unwrap(),b"\x1b[H");assert!(out.chunk(99).is_none());
    assert_eq!(parse_resize(b"120,42"),Some((120,42)));assert_eq!(parse_resize(b"0,42"),None);assert_eq!(parse_resize(b"9999,42"),None);
}

#[cfg(test)]
#[test]
fn long_poll_wakes_on_output_and_preserves_offsets() {
    let output = Arc::new(SharedOutput::default());
    let stop = Arc::new(AtomicBool::new(false));
    let reader = output.clone();
    let reader_stop = stop.clone();
    let worker = std::thread::spawn(move || reader.wait_chunk(0, &reader_stop));
    output.append(b"abc");
    assert_eq!(worker.join().unwrap(), Some(b"abc".to_vec()));
    output.append(b"def");
    assert_eq!(output.wait_chunk(3, &stop), Some(b"def".to_vec()));
    assert_eq!(output.wait_chunk(99, &stop), None);
    stop.store(true, Ordering::Release);
    assert_eq!(output.wait_chunk(6, &stop), Some(Vec::new()));
}
