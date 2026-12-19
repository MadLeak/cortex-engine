//! Replays rust/fixtures/golden/hub_pages.json (recorded from scripts/cortex_hub.py and hub_oauth.py by
//! rust/tools/gen_golden_hub_pages.py): login_next, the sign-in page, the invitation page, the approval page, escaping.
use cortex_hub_http::pages::*;
use serde_json::Value;

/// The goldens were recorded from the Python hub's old look. The pages were restyled (the Cozy design), so the style
/// block and the theme boot script are left out of the comparison: everything else (the text, the form, its fields and
/// their names, the placeholders the hub fills in) still has to be what Python renders.
fn unstyled(page: &str) -> String {
    let mut out = page.to_string();
    for (open, close) in [("<style>", "</style>"), ("<script data-boot>", "</script>")] {
        while let Some(a) = out.find(open) {
            let b = out[a..]
                .find(close)
                .map_or(out.len(), |i| a + i + close.len());
            out.replace_range(a..b, "");
        }
    }
    while out.contains("\n\n") {
        out = out.replace("\n\n", "\n");
    }
    out
}

#[test]
fn the_pages_are_what_python_renders() {
    let g: Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/golden/hub_pages.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    for c in g["next"].as_array().unwrap() {
        assert_eq!(login_next(&s(&c[0])), s(&c[1]), "next {c}");
    }
    for c in g["login"].as_array().unwrap() {
        assert_eq!(
            unstyled(&login_page(&s(&c[0]), &s(&c[1]))),
            unstyled(&s(&c[2])),
            "login {}",
            c[0]
        );
    }
    for c in g["invite"].as_array().unwrap() {
        let inv = (!c[0].is_null()).then_some(&c[0]);
        assert_eq!(
            unstyled(&invite_page(&s(&c[1]), inv)),
            unstyled(&s(&c[2])),
            "invite {c}"
        );
    }
    for c in g["approve"].as_array().unwrap() {
        assert_eq!(
            unstyled(&approve_page(&s(&c[0]), &s(&c[1]), &s(&c[2]), &s(&c[3]))),
            unstyled(&s(&c[4]))
        );
    }
    for c in g["escape"].as_array().unwrap() {
        assert_eq!(esc(&s(&c[0])), s(&c[1]));
    }
}
