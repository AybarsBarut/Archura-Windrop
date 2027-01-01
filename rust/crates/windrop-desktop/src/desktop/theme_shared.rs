pub(crate) fn builtins() -> &'static [Value] {
    static PACKS: OnceLock<Vec<Value>> = OnceLock::new();
    macro_rules! packs {
        ($($id:literal),*)=>{vec![$(serde_json::from_str(include_str!(concat!("../../../../../app/themes/",$id,".windroptheme"))).expect($id)),*]}
    }
    PACKS.get_or_init(|| {
        packs!(
            "system",
            "blue",
            "indigo",
            "rose",
            "teal",
            "colourful",
            "comic",
            "ink",
            "macos"
        )
    })
}
