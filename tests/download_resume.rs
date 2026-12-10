//! Resume test (SHIP_PLAN P4 done-when): a download that dies mid-file keeps
//! its `.part`, and the next run continues from where it stopped instead of
//! restarting. Serves a fake HF API + blob from a local python server.
use std::process::{Child, Command, Stdio};

fn data() -> Vec<u8> {
    b"ZORVIK-FAKE-GGUF-0123456789abcdef".repeat(4) // 124 bytes
}

fn spawn_server(flaky: bool) -> (Child, u16) {
    let fl = if flaky { "True" } else { "False" };
    let script = format!(
        r#"
import http.server, socketserver, sys, threading, time
DATA = b"ZORVIK-FAKE-GGUF-0123456789abcdef" * 4
FLAKY = {flaky}
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        if self.path.startswith("/api/"):
            body = (chr(123) + '"siblings":[' + chr(123) + '"rfilename":"model-Q4_K_M.gguf","size":' + str(len(DATA)) + chr(125) + ']' + chr(125)).encode()
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        if not self.path.endswith("resolve/main/model-Q4_K_M.gguf"):
            self.send_response(404); self.end_headers(); return
        rng = self.headers.get("Range")
        start = int(rng.split("=")[1].split("-")[0]) if rng else 0
        self.send_response(206 if rng else 200)
        self.send_header("Content-Length", str(len(DATA) - start))
        self.end_headers()
        chunk = DATA[start:start + 30] if (FLAKY and start == 0) else DATA[start:]
        self.wfile.write(chunk)
        self.wfile.flush()
        if FLAKY and start == 0:
            # Die mid-transfer: the client must keep its .part.
            time.sleep(0.1)
            self.connection.close()
class S(socketserver.ThreadingTCPServer):
    allow_reuse_address = True
srv = S(("127.0.0.1", 0), H)
print(srv.server_address[1], flush=True)
srv.serve_forever()
"#,
        flaky = fl,
    );
    let mut child = Command::new("python3")
        .arg("-c")
        .arg(script)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("python3");
    // Read the bound port from the server's stdout.
    let mut port = String::new();
    let mut out = std::io::BufReader::new(child.stdout.take().unwrap());
    std::io::BufRead::read_line(&mut out, &mut port).expect("read port");
    let port: u16 = port.trim().parse().expect("port number");
    (child, port)
}

#[test]
fn interrupted_download_resumes() {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    // cache_dir is fixed (~/.cache/zorvik), so use a unique repo name and
    // clean it up after.
    let repo = format!("zorvik-test/resume-{}", std::process::id());
    let (mut srv, port) = spawn_server(true);
    unsafe { std::env::set_var("ZORVIK_HF_BASE", format!("http://127.0.0.1:{port}")) };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let notify = |_| {};
    // First run: server dies mid-transfer -> Err, .part kept.
    let e1 = zorvik::download::ensure(&format!("{repo}:Q4"), &cancel, &notify);
    assert!(e1.is_err(), "expected the flaky run to fail");
    let dir_path = zorvik::download::model_dir(&repo);
    let part = dir_path.join("model-Q4_K_M.gguf.part");
    assert!(part.is_file(), ".part should be kept for resume");
    let kept = std::fs::metadata(&part).unwrap().len();
    assert!(kept > 0 && kept < data().len() as u64, "partial: {kept}");
    // Second run: same server, now stable -> resumes and completes.
    // (The flaky flag only breaks the first, start==0 request; resume sends
    // Range so it will not trigger again.)
    let got = zorvik::download::ensure(&format!("{repo}:Q4"), &cancel, &notify);
    let path = got.expect("resume should succeed").expect("path");
    assert_eq!(std::fs::read(&path).unwrap(), data());
    assert!(!part.exists(), ".part renamed into place");
    let _ = srv.kill();
    let _ = srv.wait();
    let _ = std::fs::remove_dir_all(&dir_path);
}
