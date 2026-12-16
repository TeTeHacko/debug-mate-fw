//! The client icons are the same pictures as C's `dm_client.c`.

use dm_core::client::{ICON_SIZE, Icon};

#[test]
fn icons_match_c() {
    let src = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../components/dm_core/src/dm_client.c"
    ))
    .unwrap();
    for (name, icon) in [("s_android", Icon::Android), ("s_pc", Icon::Pc)] {
        let start = src
            .find(&format!("{name}[DM_CLIENT_ICON_SIZE] = {{"))
            .unwrap();
        let body = &src[start..start + src[start..].find("};").unwrap()];
        let rows: Vec<&str> = body.split('"').skip(1).step_by(2).collect();
        assert_eq!(rows, icon.rows().to_vec(), "{name}");
        for r in icon.rows() {
            assert_eq!(r.len(), ICON_SIZE);
            assert!(r.chars().all(|c| c == '#' || c == '.'));
        }
    }
}
