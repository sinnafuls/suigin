use super::*;

fn stats(json: &str) -> Stats {
    serde_json::from_str(json).unwrap()
}

#[test]
fn every_check_must_pass_and_a_missing_field_fails_closed() {
    let goal = GoalProfile::parse(
        r#"{"game":"g","at_least":{"level":10,"gem":5},"required":["godhuman"]}"#,
    )
    .unwrap();
    let cases: [(&str, &[&str]); 6] = [
        (
            r#"{"game":"g","values":{"level":10,"gem":6},"flags":{"godhuman":true}}"#,
            &[],
        ),
        (
            r#"{"game":"g","values":{"level":9.5,"gem":6},"flags":{"godhuman":true}}"#,
            &["level"],
        ),
        (
            r#"{"game":"g","values":{"level":10},"flags":{"godhuman":true}}"#,
            &["gem"],
        ),
        (
            r#"{"game":"g","values":{"level":10,"gem":5},"flags":{}}"#,
            &["godhuman"],
        ),
        (
            r#"{"game":"g","values":{"level":10,"gem":5},"flags":{"godhuman":false}}"#,
            &["godhuman"],
        ),
        (
            r#"{"game":"other","values":{"level":10,"gem":5},"flags":{"godhuman":true}}"#,
            &["game"],
        ),
    ];
    for (file, missing) in cases {
        assert_eq!(goal.missing(&stats(file)), missing, "{file}");
    }
}

#[test]
fn bad_text_says_where_and_an_empty_goal_is_refused() {
    let cases = [
        ("{\n  \"at_least\": {\"level\" 1}\n}", "line 2 column"),
        ("{\n\"at_lest\": {}}", "line 2 column"),
        ("{}", "no check"),
        (r#"{"game":"g"}"#, "no check"),
    ];
    for (text, part) in cases {
        let why = GoalProfile::parse(text).unwrap_err();
        assert!(why.contains(part), "{why}");
    }
}

#[test]
fn the_templates_parse() {
    for template in [BLOX_FRUITS, PET_SIMULATOR_99] {
        assert!(GoalProfile::parse(template).unwrap().checks_stats());
    }
}
