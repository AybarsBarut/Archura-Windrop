// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use windrop_core::{
    persistence::AppPaths,
    protocols::{ProtocolSpec, Readiness, ShareProtocol},
    settings::Settings,
};

#[derive(Default)]
pub(super) struct Probe(Mutex<Vec<Value>>);
impl ShareProtocol for Probe {
    fn apply(&self, _: &Settings) {}
    fn look(&self, _: bool) {}
    fn answer(&self, _: &str, _: bool) {}
    fn cancel(&self, _: &str) {}
    fn send_files(&self, _: &str, _: &str, _: &[String]) {}
    fn submit(&self, cmd: &Value) -> Result<(), String> {
        self.0.lock().unwrap().push(cmd.clone());
        Ok(())
    }
}
pub(super) fn fake_spec(id: &str, probe: Arc<Probe>) -> ProtocolSpec {
    ProtocolSpec {
        name: format!("plugin:{id}"),
        enabled: Box::new(|_| true),
        owns_peer: Box::new(|_| true),
        owns_request: Box::new(|_| false),
        detect: Box::new(Readiness::yes),
        create: Box::new(move || probe.clone()),
        sends_urls: false,
        untrusted_names: true,
        resident: false,
    }
}
#[test]
fn bar_menu_dialog_rpc() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let temp = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(&temp.path().join("profile"), &temp.path().join("app"));
        let id = "org.example.qa.ui";
        let root = paths.plugins.join(id);
        std::fs::create_dir_all(&root).unwrap();
        let mut manifest: Value = serde_json::from_str(include_str!(
            "../../../../../docs/plugins/folder-drop/plugin.json"
        ))
        .unwrap();
        manifest["api"] = json!(3);
        manifest["id"] = json!(id);
        manifest["permissions"] =
            json!(["send-files", "receive-files", "ui-bar", "ui-menu", "dialog"]);
        std::fs::write(root.join("plugin.json"), manifest.to_string()).unwrap();
        std::fs::write(root.join("folder-drop.exe"), b"not executable").unwrap();
        let probe = Arc::new(Probe::default());
        let d = Desktop {
            core: CoreRuntime::new(paths, vec![fake_spec(id, probe.clone())]),
            accounts: Default::default(),
            catalog: Default::default(),
            plugin_ui: Default::default(),
            staged: Default::default(),
        };
        exercise(&d, id, &probe).await;
    });
}
pub(super) async fn exercise(d: &Desktop, id: &str, probe: &Probe) {
    let protocol = format!("plugin:{id}");
    let frame = |name: &str, args: Value| json!({"event":"plugin.call","protocol":protocol,"data":{"name":name,"id":name,"args":args}});
    let action = |src: &str, key: &str| json!({"pluginId":protocol,"actionId":key,"source":src,"peerId":format!("{protocol}:peer1")});
    let actions = json!([{"id":"run","label":"执行","primary":true},{"id":"off","label":"禁用","enabled":false}]);
    d.dispatch_plugin_call(
        &frame("set_bar", json!({"text":"工作中","actions":actions})),
        |_| unreachable!(),
    )
    .await;
    d.dispatch_plugin_call(
        &frame("set_menu", json!({"tray":actions,"peer":actions})),
        |_| unreachable!(),
    )
    .await;
    {
        let ui = d.plugin_ui.lock().unwrap();
        assert_eq!(ui.snapshot().0.len(), 1, "{:?}", probe.0.lock().unwrap());
        assert_eq!(ui.tray()[0].items.len(), 2);
        assert_eq!(ui.snapshot().1[&protocol][0]["id"], "run");
    }
    for source in ["bar", "tray", "peer"] {
        assert!(d.plugin_action(&action(source, "off")).is_err());
        assert!(d.plugin_action(&action(source, "ghost")).is_err());
        d.plugin_action(&action(source, "run")).unwrap();
        let log = probe.0.lock().unwrap();
        let cmd = log.last().unwrap();
        assert_eq!(cmd["do"], "ui_action");
        assert_eq!(cmd["source"], source);
        assert_eq!(cmd["id"], "run");
        if source == "peer" {
            assert_eq!(cmd["peer"], format!("{protocol}:peer1"));
        }
    }
    let args = json!({"title":"标题","text":"请确认","buttons":["取消","确定"],"input":{"label":"名称","value":"测试","maxLength":4}});
    d.dispatch_plugin_call(&frame("show_dialog", args.clone()), |v| {
        assert_eq!(v["title"], "标题");
        Ok(())
    })
    .await;
    assert!(d.plugin_ui.lock().unwrap().dialog().is_some());
    d.dispatch_plugin_call(&frame("show_dialog", args), |_| unreachable!())
        .await;
    assert_eq!(probe.0.lock().unwrap().last().unwrap()["error"], "busy");
    assert!(d
        .answer_plugin_dialog(&json!({"dialogId":"wrong","buttonIndex":0}))
        .await
        .is_err());
    assert!(d
        .answer_plugin_dialog(&json!({"dialogId":"show_dialog","buttonIndex":2}))
        .await
        .is_err());
    let ok = json!({"dialogId":"show_dialog","buttonIndex":1,"inputValue":"12345"});
    d.answer_plugin_dialog(&ok).await.unwrap();
    assert!(d.answer_plugin_dialog(&ok).await.is_err());
    let reply = probe.0.lock().unwrap().last().unwrap().clone();
    assert_eq!(reply["button"], 1);
    assert_eq!(reply["text"], "1234");
    assert_eq!(reply["do"], "reply");
    d.plugin_ui.lock().unwrap().retain_granted(&[]);
    assert!(d.plugin_action(&action("tray", "run")).is_err());
    assert!(d.plugin_ui.lock().unwrap().snapshot().0.is_empty());
}
