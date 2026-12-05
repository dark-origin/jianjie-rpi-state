//! 集成行为测试（T5.3）：通过公开 API 验证规格 AC 的可自动化部分。
//!
//! 宿主交互部分（面板渲染、IndependentRun 实调、TUI 画面）需人工验证。

use jianjie_rpi_state::brief::{brief_prompt, clamp_brief};
use jianjie_rpi_state::enhance::{enhance_prompt, is_enhance_key};
use jianjie_rpi_state::status::git;
use jianjie_rpi_state::status::render::compose_status_line;

// ---- FR-1 状态栏 ----

#[test]
fn ac11_status_line_performance_fields() {
    let store = jianjie_rpi_state::events::StateStore {
        model_id: "auto/glm-5.3-flash".into(),
        cwd: String::from_utf8(vec![0x44, 0x3A, 0x5C, 0x70, 0x72, 0x6F, 0x6A]).unwrap(),
        input_tokens: 1957,
        output_tokens: 104,
        last_speed: Some(54.0),
        last_latency: Some(2.4),
        last_turn_tokens: 214_000,
        rounds: 1,
        requests: 3,
        tools: 2,
        ..Default::default()
    };
    let line = compose_status_line(
        &store,
        None,
        true,
        jianjie_rpi_state::status::render::DEFAULT_SEGMENTS,
    );
    assert!(line.contains("⚡ 54.0 tok/s"));
    assert!(line.contains("◷ 2.4s"));
    assert!(line.contains("◆ 214K"));
    assert!(line.contains("↻ 1"));
    assert!(line.contains("◇ 3"));
    assert!(line.contains("⌘ 2"));
}

#[test]
fn ac13_git_parse() {
    let info =
        git::parse("## main...origin/main\n M a.rs\n?? b.txt\n", "D:/work/demo-repo").unwrap();
    assert_eq!(info.name, "demo-repo");
    assert_eq!(info.branch, "main");
}

#[test]
fn ac14_compose_never_panics_on_empty() {
    let store = jianjie_rpi_state::events::StateStore::default();
    let _ = compose_status_line(
        &store,
        None,
        false,
        jianjie_rpi_state::status::render::DEFAULT_SEGMENTS,
    );
    let _ = compose_status_line(
        &store,
        None,
        true,
        jianjie_rpi_state::status::render::DEFAULT_SEGMENTS,
    );
}

// ---- FR-2 brief ----

#[test]
fn ac22_brief_clamped() {
    let long = "字".repeat(300);
    assert!(clamp_brief(&long, 150).chars().count() <= 150);
}

#[test]
fn ac22_brief_template_rules() {
    let p = brief_prompt("历史", "需求");
    assert!(p.contains("只描述需求，不解答"));
    assert!(p.contains("<Histories>"));
    assert!(p.contains("<Prompt>"));
}

// ---- FR-3 enhance ----

#[test]
fn ac31_enhance_template_sections() {
    let p = enhance_prompt("历史", "草稿");
    for section in ["## 任务目标", "## 输出要求", "## 任务约束", "## 注意事项"] {
        assert!(p.contains(section));
    }
}

#[test]
fn ac33_f2_only_press() {
    assert!(is_enhance_key(r#"{"key":"f2","kind":"press"}"#, "f2"));
    assert!(!is_enhance_key(r#"{"key":"f2","kind":"release"}"#, "f2"));
    assert!(!is_enhance_key(
        r#"{"key":"f2","kind":"press","ctrl":true}"#,
        "f2"
    ));
}
