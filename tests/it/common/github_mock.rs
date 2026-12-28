//! In-process loopback GitHub REST + Git Smart HTTP v1 mock server backed by a
//! real bare Git repository for `forkctl` lifecycle tests.

use std::{
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use serde_json::{Value, json};

#[derive(Debug, Clone)]
pub(crate) struct RecordedCall {
    pub method: String,
    pub path: String,
    pub body: Value,
}

#[derive(Debug, Clone)]
struct StoredPr {
    number: u64,
    html_url: String,
    title: String,
    body: String,
    head_ref: String,
    base_ref: String,
    draft: bool,
    owner: String,
    repo: String,
}

struct SharedState {
    bare_repo: PathBuf,
    calls: Vec<RecordedCall>,
    prs: Vec<StoredPr>,
    default_branch: Option<String>,
    fail_op: Option<String>,
    race_ref_before_push: Option<(String, String)>,
}

pub(crate) struct MockGitHub {
    addr: SocketAddr,
    state: Arc<Mutex<SharedState>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl MockGitHub {
    pub(crate) fn start(bare_repo: PathBuf) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback mock server");
        listener
            .set_nonblocking(true)
            .expect("set_nonblocking on mock listener");
        let addr = listener.local_addr().expect("mock local_addr");
        let state = Arc::new(Mutex::new(SharedState {
            bare_repo,
            calls: Vec::new(),
            prs: Vec::new(),
            default_branch: None,
            fail_op: None,
            race_ref_before_push: None,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let thread_state = Arc::clone(&state);
        let thread_stop = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            while !thread_stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                        handle_connection(stream, &thread_state);
                    }
                    Err(err) if err.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            addr,
            state,
            stop,
            handle: Some(handle),
        }
    }

    pub(crate) fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    pub(crate) fn fail_op(&self, op: &str) {
        self.state.lock().unwrap().fail_op = Some(op.to_owned());
    }

    pub(crate) fn race_ref_before_push(&self, ref_name: &str, target_rev: &str) {
        self.state.lock().unwrap().race_ref_before_push =
            Some((ref_name.to_owned(), target_rev.to_owned()));
    }

    pub(crate) fn calls(&self) -> Vec<RecordedCall> {
        self.state.lock().unwrap().calls.clone()
    }

    pub(crate) fn default_branch(&self) -> Option<String> {
        self.state.lock().unwrap().default_branch.clone()
    }
}

impl Drop for MockGitHub {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(self.addr);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn handle_connection(mut stream: TcpStream, state: &Arc<Mutex<SharedState>>) {
    let Some((method, target, body)) = read_http_request(&stream) else {
        return;
    };

    let (status, content_type, resp_body) = dispatch(&method, &target, &body, state);
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        resp_body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(&resp_body);
    let _ = stream.flush();
}

fn read_http_request(stream: &TcpStream) -> Option<(String, String, Vec<u8>)> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut request_line = String::new();
    let bytes_read = reader.read_line(&mut request_line).ok()?;
    (bytes_read > 0).then_some(())?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_owned();
    let target = parts.next()?.to_owned();
    let mut content_length: usize = 0;
    let mut chunked = false;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse().unwrap_or(0);
            } else if k.eq_ignore_ascii_case("transfer-encoding")
                && v.to_ascii_lowercase().contains("chunked")
            {
                chunked = true;
            }
        }
    }
    let body = if chunked {
        read_chunked_body(&mut reader)
    } else if content_length > 0 {
        let mut buf = vec![0u8; content_length];
        reader.read_exact(&mut buf).ok()?;
        buf
    } else {
        Vec::new()
    };
    Some((method, target, body))
}

fn read_chunked_body(reader: &mut BufReader<TcpStream>) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let mut size_line = String::new();
        if reader.read_line(&mut size_line).unwrap_or(0) == 0 {
            break;
        }
        let hex = size_line.trim().split(';').next().unwrap_or("0");
        let size = usize::from_str_radix(hex, 16).unwrap_or(0);
        if size == 0 {
            break;
        }
        let mut chunk = vec![0u8; size];
        if reader.read_exact(&mut chunk).is_err() {
            break;
        }
        out.extend_from_slice(&chunk);
        let mut crlf = [0u8; 2];
        let _ = reader.read_exact(&mut crlf);
    }
    out
}

fn dispatch(
    method: &str,
    target: &str,
    body: &[u8],
    state: &Arc<Mutex<SharedState>>,
) -> (&'static str, &'static str, Vec<u8>) {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let json_body: Value = serde_json::from_slice(body).unwrap_or(Value::Null);

    let bare = {
        let mut guard = state.lock().unwrap();
        guard.calls.push(RecordedCall {
            method: method.to_owned(),
            path: target.to_owned(),
            body: json_body.clone(),
        });
        guard.bare_repo.clone()
    };

    match (method, path, query) {
        ("GET", p, "service=git-receive-pack") if p.ends_with(".git/info/refs") => {
            handle_advertise_refs(&bare)
        }
        ("POST", p, _) if p.ends_with(".git/git-receive-pack") => {
            handle_receive_pack(body, &bare, state)
        }
        _ => {
            let segments: Vec<&str> = path.trim_start_matches('/').split('/').collect();
            if let ["repos", owner, repo, rest @ ..] = segments.as_slice() {
                let mut guard = state.lock().unwrap();
                dispatch_repo_rest(method, owner, repo, rest, &json_body, &bare, &mut guard)
            } else {
                json_resp("404 Not Found", &json!({ "message": "Not Found" }))
            }
        }
    }
}

fn handle_advertise_refs(bare: &Path) -> (&'static str, &'static str, Vec<u8>) {
    let out = Command::new("git")
        .args([
            "receive-pack",
            "--stateless-rpc",
            "--advertise-refs",
            bare.to_str().unwrap(),
        ])
        .output()
        .expect("git receive-pack --advertise-refs");
    let mut resp = Vec::new();
    let header_line = b"# service=git-receive-pack\n";
    let pkt_len = header_line.len() + 4;
    resp.extend_from_slice(format!("{pkt_len:04x}").as_bytes());
    resp.extend_from_slice(header_line);
    resp.extend_from_slice(b"0000");
    resp.extend_from_slice(&out.stdout);
    (
        "200 OK",
        "application/x-git-receive-pack-advertisement",
        resp,
    )
}

fn handle_receive_pack(
    body: &[u8],
    bare: &Path,
    state: &Arc<Mutex<SharedState>>,
) -> (&'static str, &'static str, Vec<u8>) {
    let race_ref = state.lock().unwrap().race_ref_before_push.take();
    if let Some((ref_name, target_rev)) = race_ref {
        let resolved = git_bare_stdout(bare, &["rev-parse", &target_rev]);
        let _ = Command::new("git")
            .args([
                "--git-dir",
                bare.to_str().unwrap(),
                "update-ref",
                &ref_name,
                resolved.trim(),
            ])
            .status();
    }
    let mut child = Command::new("git")
        .args(["receive-pack", "--stateless-rpc", bare.to_str().unwrap()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn git receive-pack");
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(body);
    }
    let out = child.wait_with_output().expect("wait git receive-pack");
    (
        "200 OK",
        "application/x-git-receive-pack-result",
        out.stdout,
    )
}

fn dispatch_repo_rest(
    method: &str,
    owner: &str,
    repo: &str,
    rest: &[&str],
    body: &Value,
    bare: &Path,
    guard: &mut SharedState,
) -> (&'static str, &'static str, Vec<u8>) {
    match (method, rest) {
        ("GET", []) => json_resp(
            "200 OK",
            &json!({
                "id": 1,
                "name": repo,
                "full_name": format!("{owner}/{repo}"),
                "default_branch": guard.default_branch.as_deref().unwrap_or("main")
            }),
        ),
        ("GET", ["git", "commits", sha]) => handle_get_commit(owner, repo, sha, bare),
        ("POST", ["git", "refs"]) => handle_create_ref(owner, repo, body, bare, guard),
        ("PATCH", []) => handle_patch_repo(owner, repo, body, bare, guard),
        (_, ["pulls", ..]) => dispatch_pulls_rest(method, owner, repo, rest, body, bare, guard),
        _ => json_resp("404 Not Found", &json!({ "message": "Not Found" })),
    }
}

fn handle_get_commit(
    owner: &str,
    repo: &str,
    sha: &str,
    bare: &Path,
) -> (&'static str, &'static str, Vec<u8>) {
    let ok = Command::new("git")
        .args([
            "--git-dir",
            bare.to_str().unwrap(),
            "cat-file",
            "-e",
            &format!("{sha}^{{commit}}"),
        ])
        .status()
        .is_ok_and(|s| s.success());
    if ok {
        json_resp(
            "200 OK",
            &json!({
                "sha": sha,
                "node_id": "C_mock",
                "url": format!("https://api.github.com/repos/{owner}/{repo}/git/commits/{sha}"),
                "html_url": format!("https://github.com/{owner}/{repo}/commit/{sha}"),
                "message": "commit",
                "tree": { "sha": sha, "url": "" },
                "parents": []
            }),
        )
    } else {
        json_resp("404 Not Found", &json!({ "message": "Not Found" }))
    }
}

fn handle_create_ref(
    owner: &str,
    repo: &str,
    body: &Value,
    bare: &Path,
    guard: &SharedState,
) -> (&'static str, &'static str, Vec<u8>) {
    let ref_name = body["ref"].as_str().unwrap_or("");
    let sha = body["sha"].as_str().unwrap_or("");
    let exists = guard.fail_op.as_deref() == Some("git_create_ref")
        || Command::new("git")
            .args([
                "--git-dir",
                bare.to_str().unwrap(),
                "rev-parse",
                "--verify",
                "--quiet",
                ref_name,
            ])
            .status()
            .is_ok_and(|s| s.success());
    if exists {
        return json_resp(
            "422 Unprocessable Entity",
            &json!({ "message": "Reference already exists" }),
        );
    }
    let status = Command::new("git")
        .args([
            "--git-dir",
            bare.to_str().unwrap(),
            "update-ref",
            ref_name,
            sha,
        ])
        .status()
        .expect("update-ref");
    if status.success() {
        json_resp(
            "201 Created",
            &json!({
                "ref": ref_name,
                "node_id": "REF_mock",
                "url": format!("https://api.github.com/repos/{owner}/{repo}/git/{ref_name}"),
                "object": { "type": "commit", "sha": sha, "url": "" }
            }),
        )
    } else {
        json_resp(
            "422 Unprocessable Entity",
            &json!({ "message": "Reference update failed" }),
        )
    }
}

fn handle_patch_repo(
    owner: &str,
    repo: &str,
    body: &Value,
    bare: &Path,
    guard: &mut SharedState,
) -> (&'static str, &'static str, Vec<u8>) {
    if guard.fail_op.as_deref() == Some("repos_update") {
        return json_resp("403 Forbidden", &json!({ "message": "Forbidden" }));
    }
    if let Some(branch) = body["default_branch"].as_str() {
        guard.default_branch = Some(branch.to_owned());
        let _ = Command::new("git")
            .args([
                "--git-dir",
                bare.to_str().unwrap(),
                "symbolic-ref",
                "HEAD",
                &format!("refs/heads/{branch}"),
            ])
            .status();
    }
    json_resp(
        "200 OK",
        &json!({
            "id": 1,
            "name": repo,
            "full_name": format!("{owner}/{repo}"),
            "default_branch": guard.default_branch.as_deref().unwrap_or("main")
        }),
    )
}

fn dispatch_pulls_rest(
    method: &str,
    owner: &str,
    repo: &str,
    rest: &[&str],
    body: &Value,
    bare: &Path,
    guard: &mut SharedState,
) -> (&'static str, &'static str, Vec<u8>) {
    match (method, rest) {
        ("GET", ["pulls"]) => {
            if guard.fail_op.as_deref() == Some("pulls_list") {
                return json_resp("404 Not Found", &json!({ "message": "Not Found" }));
            }
            let pulls: Vec<Value> = guard.prs.iter().map(|pr| pr_json(pr, bare)).collect();
            json_resp("200 OK", &Value::Array(pulls))
        }
        ("POST", ["pulls"]) => {
            if guard.fail_op.as_deref() == Some("pulls_create") {
                return json_resp("404 Not Found", &json!({ "message": "Not Found" }));
            }
            let number = u64::try_from(guard.prs.len()).unwrap_or(0) + 1;
            let pr = StoredPr {
                number,
                html_url: format!("https://github.com/{owner}/{repo}/pull/{number}"),
                title: body["title"].as_str().unwrap_or("").to_owned(),
                body: body["body"].as_str().unwrap_or("").to_owned(),
                head_ref: body["head"].as_str().unwrap_or("").to_owned(),
                base_ref: body["base"].as_str().unwrap_or("").to_owned(),
                draft: body["draft"].as_bool().unwrap_or(false),
                owner: owner.to_owned(),
                repo: repo.to_owned(),
            };
            let rendered = pr_json(&pr, bare);
            guard.prs.push(pr);
            json_resp("201 Created", &rendered)
        }
        ("PATCH", ["pulls", num_str]) => {
            let num: u64 = num_str.parse().unwrap_or(0);
            let Some(pr) = guard.prs.iter_mut().find(|p| p.number == num) else {
                return json_resp("404 Not Found", &json!({ "message": "Not Found" }));
            };
            if let Some(title) = body["title"].as_str() {
                title.clone_into(&mut pr.title);
            }
            if let Some(text) = body["body"].as_str() {
                text.clone_into(&mut pr.body);
            }
            if let Some(base) = body["base"].as_str() {
                base.clone_into(&mut pr.base_ref);
            }
            let rendered = pr_json(pr, bare);
            json_resp("200 OK", &rendered)
        }
        ("GET", ["pulls", num_str]) => {
            let num: u64 = num_str.parse().unwrap_or(0);
            let Some(pr) = guard.prs.iter().find(|p| p.number == num) else {
                return json_resp("404 Not Found", &json!({ "message": "Not Found" }));
            };
            let rendered = pr_json(pr, bare);
            json_resp("200 OK", &rendered)
        }
        _ => json_resp("404 Not Found", &json!({ "message": "Not Found" })),
    }
}

fn pr_json(pr: &StoredPr, bare: &Path) -> Value {
    let head_sha = git_bare_stdout(bare, &["rev-parse", &format!("refs/heads/{}", pr.head_ref)]);
    let base_sha = git_bare_stdout(bare, &["rev-parse", &format!("refs/heads/{}", pr.base_ref)]);
    json!({
        "number": pr.number,
        "html_url": pr.html_url,
        "title": pr.title,
        "body": pr.body,
        "draft": pr.draft,
        "head": {
            "ref": pr.head_ref,
            "sha": head_sha.trim(),
            "repo": {
                "full_name": format!("{}/{}", pr.owner, pr.repo)
            }
        },
        "base": {
            "ref": pr.base_ref,
            "sha": base_sha.trim(),
            "repo": {
                "full_name": format!("{}/{}", pr.owner, pr.repo)
            }
        }
    })
}

fn git_bare_stdout(bare: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("--git-dir")
        .arg(bare)
        .args(args)
        .output()
        .expect("git bare helper");
    String::from_utf8(out.stdout).unwrap_or_default()
}

fn json_resp(status: &'static str, value: &Value) -> (&'static str, &'static str, Vec<u8>) {
    (
        status,
        "application/json",
        serde_json::to_vec(value).unwrap_or_default(),
    )
}
