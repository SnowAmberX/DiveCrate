mod app;
mod conflicts;
mod controller;
mod core;
mod deployment;
#[cfg(test)]
mod flows;
mod form;
mod import;
mod migration;
mod picker;
mod presentation;
mod protocol;
mod screen;
mod settings_discovery;
mod tools;
mod update_transport;
mod updates;

use anyhow::{Context, Result};
use app::{App, Command, Data, Desktop};
use controller::{Controller, Message};
use divecrate::api::DeploymentProgress;
use form::{Answers, Dialogs, Form};
use picker::Kind;
use protocol::Output;
use std::{
    io::{self, BufRead},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
};

#[derive(Clone)]
struct Bridge {
    events: mpsc::Sender<Message>,
    deployment: DeploymentProgress,
}

impl Desktop for Bridge {
    fn settings_candidates(&self) -> Vec<PathBuf> {
        settings_discovery::discover()
    }

    fn game_candidates(&self) -> Vec<PathBuf> {
        divecrate::discover_game_installations()
    }

    fn launch_game(&self, core: &mut core::Core) -> Result<()> {
        core.launch_game()
    }

    fn deploy_operation(
        &self,
        core: &mut core::Core,
        method: &str,
        input: serde_json::Value,
    ) -> Result<serde_json::Value> {
        let _ = self.events.send(Message::WatchDeployment(true));
        let result = core.call_with_deployment_progress(method, input, &self.deployment);
        let _ = self.events.send(Message::WatchDeployment(false));
        result
    }

    fn loader_runtime(&self, core: &mut core::Core, mod_id: Option<&str>) -> serde_json::Value {
        core.loader_runtime(mod_id)
            .unwrap_or_else(|_| serde_json::json!({"state":"unverified"}))
    }

    #[cfg(windows)]
    fn grant_system_settings(&self, core: &mut core::Core) -> Result<Option<(String, PathBuf)>> {
        core.grant_system_settings().map(Some)
    }

    fn display(&self, data: &Data) {
        let _ = self.events.send(Message::Display(Box::new(data.clone())));
    }
}

impl Dialogs for Bridge {
    fn ask(&self, form: &Form) -> Result<Option<Answers>> {
        let (response, answer) = mpsc::sync_channel(1);
        self.events
            .send(Message::Ask(Box::new(screen::ActiveForm {
                form: form.clone(),
                response,
            })))
            .map_err(|_| anyhow::anyhow!("窗口已经关闭"))?;
        answer.recv().context("窗口已经关闭")
    }

    fn pick_paths(&self, kind: Kind, title: &str) -> Result<Vec<PathBuf>> {
        let (response, answer) = mpsc::sync_channel(1);
        self.events
            .send(Message::Pick(kind, title.into(), response))
            .map_err(|_| anyhow::anyhow!("窗口已关闭，未选择文件"))?;
        answer.recv().context("窗口已关闭，未选择文件")?
    }
}

fn worker(program: &Path, ui: Bridge, rx: mpsc::Receiver<Command>) {
    let mut app = match App::new(program, ui.clone()) {
        Ok(app) => app,
        Err(error) => {
            ui.display(&Data {
                status: error.to_string(),
                warning: true,
                ..Data::default()
            });
            let _ = ui.events.send(Message::Idle);
            return;
        }
    };
    app.process(Command::Start);
    app.discover_at_open();
    let _ = ui.events.send(Message::Idle);
    for command in rx {
        if matches!(command, Command::Shutdown) {
            break;
        }
        app.process(command);
        app.discover_at_open();
        let _ = ui.events.send(Message::Idle);
    }
}

fn read_input(input: impl BufRead, tx: &mpsc::Sender<Message>) {
    for line in input.lines() {
        match line {
            Ok(line) => match serde_json::from_str(&line) {
                Ok(input) => {
                    if tx.send(Message::Input(input)).is_err() {
                        return;
                    }
                }
                // A parse error can contain the original message. Do not log user data.
                Err(_) => eprintln!("收到无法识别的桌面请求。"),
            },
            Err(error) => {
                eprintln!("读取桌面请求失败。{error}");
                break;
            }
        }
    }
    let _ = tx.send(Message::Disconnected);
}

fn main() -> Result<()> {
    let program = divecrate::fsx::desktop_root()?;
    let (events, inbox) = mpsc::channel();
    let (commands, pending) = mpsc::channel();
    let deployment = DeploymentProgress::default();
    let mut controller = Controller::new(deployment.clone());
    let mut output = io::stdout().lock();
    controller.enable_catalog(events.clone());
    controller.start(&mut output)?;

    let bridge = Bridge {
        events: events.clone(),
        deployment,
    };
    let runner = thread::spawn(move || {
        let events = bridge.events.clone();
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            worker(&program, bridge, pending);
        }))
        .is_err()
        {
            let _ = events.send(Message::Crashed);
        }
    });
    // stdin can still be blocked on a read after an accepted close. Only the
    // worker needs joining since it owns the open library and its lock.
    thread::spawn(move || read_input(io::stdin().lock(), &events));
    let result = controller.run(&inbox, &commands, &mut output);
    // Also unwind an active form or picker if the parent exits or stdout fails.
    drop(controller);
    drop(inbox);
    let _ = commands.send(Command::Shutdown);
    runner
        .join()
        .map_err(|_| anyhow::anyhow!("资料库工作线程意外结束"))?;
    if result? {
        Output::Shutdown.send(&mut output)?;
    }
    Ok(())
}
