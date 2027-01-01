include!("plugins_shared.rs");
impl Desktop {
    pub(super) async fn answer_dialog(&self, _app: &AppHandle, a: &Value) -> Reply {
        self.answer_plugin_dialog(a).await
    }

    pub(super) async fn plugin_call(&self, app: &AppHandle, frame: &Value) {
        self.dispatch_plugin_call(frame, |init| {
            open(app, "module-dialog", None)?;
            let _ = app.emit_to("module-dialog", "nd://dialog-init", init);
            Ok(())
        }).await;
        let _ = self.publish(app);
        native::update(app, &self.core);
    }
}
