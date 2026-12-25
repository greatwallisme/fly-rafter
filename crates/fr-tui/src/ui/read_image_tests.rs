use super::tool_lines;
use crate::env::ColorMode;
use crate::model::Model;
use crate::model::ToolCard;
use crate::theme::Palette;

fn rendered(card: &ToolCard, expanded: bool) -> String {
    let palette = Palette::default();
    let mode = ColorMode::Sixteen;
    let model = Model::new("s", "/work");
    let mut card = card.clone();
    card.expanded = expanded;
    tool_lines(&model, &card, 0, &palette, mode, 80)
        .iter()
        .flat_map(|line| line.spans.iter())
        .map(|span| span.content.as_ref())
        .collect()
}

fn real_result() -> String {
    "<path>/tmp/shot.png</path>\n<type>image</type>\n<content>\n\
     image/png image, 360x240 px, 1536 bytes (downscaled from 720x480 px; \
     multiply coordinates by 2.00 to locate features in the original file)\n\
     </content>\n[image: shot.png 360x240] image/png · 1.5KB"
        .to_owned()
}

fn image_card(result: String) -> ToolCard {
    ToolCard {
        call_id: "c1".to_owned(),
        name: "read_image".to_owned(),
        arguments: serde_json::json!({"file_path": "/tmp/shot.png"}).to_string(),
        created_ms: 1,
        started_ms: Some(1),
        finished_ms: Some(2),
        error: Some(false),
        result: Some(result),
        expanded: false,
    }
}

#[test]
fn read_image_result_renders_only_the_metadata_card() {
    let card = image_card(real_result());
    let collapsed = rendered(&card, false);
    assert!(
        collapsed.contains("▣ [image: shot.png 360x240] image/png · 1.5KB"),
        "{collapsed:?}"
    );
    assert!(!collapsed.contains("<path>"), "{collapsed:?}");
    assert!(!collapsed.contains("image/png image"), "{collapsed:?}");

    let expanded = rendered(&card, true);
    assert!(
        expanded.contains("▣ [image: shot.png 360x240] image/png · 1.5KB"),
        "{expanded:?}"
    );
    assert!(expanded.contains("path /tmp/shot.png"), "{expanded:?}");
    assert!(
        expanded.contains("(downscaled from 720x480"),
        "{expanded:?}"
    );
    assert!(!expanded.contains("<path>"), "{expanded:?}");
}

#[test]
fn read_image_envelope_without_placeholder_synthesizes_card() {
    let envelope = "<path>/tmp/shot.png</path>\n<type>image</type>\n<content>\n\
                    image/png image, 360x240 px, 1536 bytes\n</content>";
    let card = image_card(envelope.to_owned());
    let rendered = rendered(&card, false);
    assert!(
        rendered.contains("▣ [image: shot.png 360x240] image/png · 1536 bytes"),
        "{rendered:?}"
    );
    assert!(!rendered.contains("<path>"), "{rendered:?}");
}
