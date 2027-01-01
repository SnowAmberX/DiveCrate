use anyhow::{Context, Result, bail, ensure};
use divecrate::{
    api::{DeploymentProgress, Session},
    model::id,
};
use serde_json::{Value, json};
use std::{fmt, path::Path};

pub struct Core {
    session: Session,
    sid: String,
    revision: u64,
}

#[derive(Debug)]
pub struct CoreError {
    pub code: String,
    message: String,
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for CoreError {}

pub fn error_is(error: &anyhow::Error, code: &str) -> bool {
    error
        .downcast_ref::<CoreError>()
        .is_some_and(|e| e.code == code)
}

impl Core {
    pub fn open(program: &Path) -> Result<(Self, Value)> {
        let mut core = Self {
            session: Session::new(program)?,
            sid: String::new(),
            revision: 0,
        };
        let hello = core.call("openSession", json!({}))?;
        core.sid = str_at(&hello, "sessionId").to_owned();
        ensure!(!core.sid.is_empty(), "管理核心未能打开会话");
        Ok((core, hello))
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn call(&mut self, method: &str, input: Value) -> Result<Value> {
        self.call_with_key(method, input, &id())
    }

    pub fn call_with_key(&mut self, method: &str, input: Value, key: &str) -> Result<Value> {
        self.exchange(method, input, key, None)
    }

    pub fn call_with_deployment_progress(
        &mut self,
        method: &str,
        input: Value,
        progress: &DeploymentProgress,
    ) -> Result<Value> {
        self.exchange(method, input, &id(), Some(progress))
    }

    fn exchange(
        &mut self,
        method: &str,
        input: Value,
        key: &str,
        progress: Option<&DeploymentProgress>,
    ) -> Result<Value> {
        let request = id();
        let envelope = json!({
            "version": 1, "requestId": request, "sessionId": self.sid,
            "expectedRev": self.revision, "requestKey": key,
            "method": method, "input": input,
        });
        let mut reply = match progress {
            Some(progress) => self
                .session
                .handle_with_deployment_progress(envelope, progress),
            None => self.session.handle(envelope),
        };
        if str_at(&reply, "requestId") != request {
            bail!("管理核心返回了不同的请求编号，请重新打开资料库");
        }
        self.revision = reply["workspaceRev"]
            .as_u64()
            .context("管理核心未返回资料库版本")?;
        if reply["error"].is_object() {
            return Err(CoreError {
                code: str_at(&reply["error"], "code").into(),
                message: str_at(&reply["error"], "message").into(),
            }
            .into());
        }
        Ok(reply["result"].take())
    }

    pub fn commit(&mut self, method: &str, preview: &Value) -> Result<Value> {
        self.call(method, token(preview))
    }

    pub fn launch_game(&mut self) -> Result<()> {
        self.session.launch_game(self.revision)
    }

    pub fn loader_runtime(&mut self, mod_id: Option<&str>) -> Result<Value> {
        self.session.loader_runtime(mod_id)
    }

    #[cfg(windows)]
    pub fn grant_system_settings(&mut self) -> Result<(String, std::path::PathBuf)> {
        self.session.grant_system_settings()
    }

    pub fn authorize_settings_edit(
        &mut self,
        root: &str,
        id: &str,
        revision: &str,
    ) -> Result<Value> {
        #[cfg(windows)]
        {
            self.session.authorize_settings_edit(root, id, revision)
        }
    }

    pub fn grant(&mut self, kind: &str, path: &Path) -> Result<String> {
        ensure!(path.is_absolute(), "请选择完整的本机路径");
        let path = path
            .to_str()
            .context("这个路径含有无法用 UTF-8 表示的字符，请先改名或换个位置")?;
        let r = self.call(
            "grantSource",
            json!({"kind": kind, "nativeSelection": path}),
        )?;
        Ok(str_at(&r, "sourceRef").to_owned())
    }

    pub fn release(&mut self, refs: &[String]) -> Result<()> {
        if !refs.is_empty() {
            self.call("release", json!({"refs": refs}))?;
        }
        Ok(())
    }

    pub fn close(&mut self) {
        if !self.sid.is_empty() && !self.session.closed {
            let _ = self.call("closeSession", json!({}));
        }
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        self.close();
    }
}

pub fn token(preview: &Value) -> Value {
    json!({"previewRef":preview["previewRef"],"digest":preview["digest"]})
}

pub fn string(node: &Value) -> &str {
    node.as_str().unwrap_or_default()
}
pub fn str_at<'a>(node: &'a Value, field: &str) -> &'a str {
    string(&node[field])
}
pub fn list(node: &Value) -> &[Value] {
    node.as_array().map_or(&[], Vec::as_slice)
}
pub fn rows<'a>(node: &'a Value, field: &str) -> &'a [Value] {
    list(&node[field])
}
pub fn strings<'a>(node: &'a Value, field: &str) -> impl Iterator<Item = &'a str> {
    rows(node, field).iter().filter_map(Value::as_str)
}
pub fn flag(node: &Value, field: &str) -> bool {
    node[field] == true
}
pub fn num(node: &Value, field: &str) -> u64 {
    node[field].as_u64().unwrap_or(0)
}

pub fn bytes(n: u64) -> String {
    if n < 1024 {
        return format!("{n} B");
    }
    let mut scaled = n as f64;
    for unit in ["KiB", "MiB", "GiB", "TiB"] {
        scaled /= 1024.0;
        if scaled < 1024.0 || unit == "TiB" {
            return format!("{scaled:.1} {unit}");
        }
    }
    unreachable!()
}

pub fn short(text: &str) -> String {
    text.chars()
        .take(8)
        .collect::<String>()
        .to_ascii_uppercase()
}

pub fn complete<T>(operation: Result<T>, cleanup: Result<()>) -> Result<T> {
    match operation {
        Ok(value) => {
            cleanup?;
            Ok(value)
        }
        Err(error) => Err(error),
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::{ffi::OsString, fs, path::PathBuf};

    #[test]
    fn grant_rejects_non_utf8_and_keeps_the_session_usable() {
        let parent = std::env::var_os("DIVECRATE_TEST_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("target/path-tests"));
        fs::create_dir_all(&parent).unwrap();
        let temp = tempfile::tempdir_in(parent).unwrap();
        let root = fs::canonicalize(temp.path()).unwrap();
        #[cfg(windows)]
        let invalid = {
            use std::os::windows::ffi::OsStringExt;
            OsString::from_wide(&[b'x' as u16, 0xd800])
        };
        let workspace = root.join("library");
        fs::create_dir(&workspace).unwrap();
        let (mut core, _) = Core::open(&root).unwrap();
        let error = core.grant("package", &root.join(invalid)).unwrap_err();
        assert!(error.to_string().contains("UTF-8"));
        let source = core.grant("workspaceRoot", &workspace).unwrap();
        core.call(
            "bindWorkspace",
            json!({"mode":"create","workspaceRootRef":source}),
        )
        .unwrap();
        let created = core
            .call(
                "createProfile",
                json!({"name":"有效预设","copyFromId":null}),
            )
            .unwrap();
        assert!(!str_at(&created, "profileId").is_empty());
        assert_eq!(
            rows(&core.call("getWorkspace", json!({})).unwrap(), "profiles").len(),
            2
        );
    }
}
