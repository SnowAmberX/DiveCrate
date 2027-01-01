use divecrate::{api::Session, model::id};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

pub struct Harness {
    pub base: PathBuf,
    pub data: PathBuf,
    pub session: Session,
    pub sid: String,
    pub rev: u64,
    // Release the workspace lock before removing the temporary directory.
    _scratch: TempDir,
}
impl Harness {
    pub fn new() -> Self {
        let scratch = workspace_temp();
        let base = scratch.path().canonicalize().unwrap();
        fs::create_dir(base.join("app")).unwrap();
        fs::create_dir(base.join("out")).unwrap();
        let data = base.join("app/Data");
        fs::create_dir(&data).unwrap();
        let session = Session::new(&base.join("app")).unwrap();
        let mut h = Self {
            base,
            data,
            session,
            sid: String::new(),
            rev: 0,
            _scratch: scratch,
        };
        h.open("create");
        h
    }
    pub fn open(&mut self, mode: &str) {
        let start = self.ok("openSession", json!({}));
        self.sid = start["sessionId"].as_str().unwrap().into();
        let dir = self.data.clone();
        let r = self.grant(&dir, "workspaceRoot");
        self.ok("bindWorkspace", json!({"workspaceRootRef":r,"mode":mode}));
    }
    pub fn reopen(&mut self) {
        self.ok("closeSession", json!({}));
        self.session = Session::new(&self.base.join("app")).unwrap();
        self.sid.clear();
        self.open("open")
    }
    pub fn send(&mut self, method: &str, input: Value, key: &str, rev: u64) -> Value {
        let result = self.session.handle(json!({
            "version":1, "requestId":id(), "requestKey":key, "expectedRev":rev,
            "sessionId":self.sid, "method":method, "input":input
        }));
        self.rev = result["workspaceRev"].as_u64().unwrap();
        result
    }
    pub fn request(&mut self, method: &str, input: Value) -> Value {
        self.send(method, input, &id(), self.rev)
    }
    pub fn ok(&mut self, method: &str, input: Value) -> Value {
        let mut reply = self.request(method, input);
        assert!(
            reply["error"].is_null(),
            "{method} failed: {}",
            reply["error"]
        );
        reply["result"].take()
    }
    pub fn state(&mut self) -> Value {
        self.ok("getWorkspace", json!({}))
    }
    pub fn grant(&mut self, path: &Path, kind: &str) -> String {
        self.ok("grantSource", json!({"kind":kind,"nativeSelection":path}))["sourceRef"]
            .as_str()
            .unwrap()
            .into()
    }
}

pub fn workspace_temp() -> TempDir {
    let mut builder = tempfile::Builder::new();
    builder.prefix("divecrate-workspace-");
    match std::env::var_os("DIVECRATE_TEST_ROOT") {
        Some(root) => builder.tempdir_in(root),
        None if cfg!(windows) => {
            let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/workspace-tests");
            fs::create_dir_all(&root).unwrap();
            builder.tempdir_in(root)
        }
        None => builder.tempdir(),
    }
    .unwrap()
}
