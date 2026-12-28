//! The request and reply of OMOcaptcha's `FuncaptchaImageTask`, as in
//! <https://docs.omocaptcha.com/en/api/funcaptcha/overview> (read 2026-12-28,
//! never run). Nothing calls OMOcaptcha yet: that needs the challenge's
//! pictures, which the app does not read.

use ram_core::SecretString;
use ram_core::challenge::ProviderAnswer;
use serde_json::{Value, json};

pub const CREATE_TASK: &str = "https://api.omocaptcha.com/v2/createTask";
pub const TASK_RESULT: &str = "https://api.omocaptcha.com/v2/getTaskResult";

pub fn create_task(key: &SecretString, image_base64: &str, question: &str) -> SecretString {
    let task = json!({
        "type": "FuncaptchaImageTask",
        "imageBase64": image_base64,
        "other": question,
    });
    SecretString::new(json!({ "clientKey": key.expose(), "task": task }).to_string())
}

pub fn task_result(key: &SecretString, task: &str) -> SecretString {
    SecretString::new(json!({ "clientKey": key.expose(), "taskId": task }).to_string())
}

/// The task's ID in a `createTask` reply.
pub fn task_id(reply: &str) -> Option<String> {
    let reply: Value = serde_json::from_str(reply).ok()?;
    (reply["errorId"] == 0)
        .then(|| reply["taskId"].as_str().map(str::to_owned))
        .flatten()
}

pub fn answer(reply: &str) -> ProviderAnswer {
    let reply: Value = serde_json::from_str(reply).unwrap_or_default();
    if reply["errorId"] != 0 {
        return ProviderAnswer::Failed;
    }
    match reply["status"].as_str() {
        Some("processing") => ProviderAnswer::Processing,
        Some("ready") => reply["solution"]["index"]
            .as_u64()
            .and_then(|index| u32::try_from(index).ok())
            .map_or(ProviderAnswer::Failed, ProviderAnswer::Index),
        _ => ProviderAnswer::Failed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_match_the_documentation() {
        let key = SecretString::from("FAKE-KEY");
        let sent: Value =
            serde_json::from_str(create_task(&key, "FAKEIMAGE", "Pick one").expose()).unwrap();
        assert_eq!(
            sent,
            json!({ "clientKey": "FAKE-KEY", "task": {
                "type": "FuncaptchaImageTask", "imageBase64": "FAKEIMAGE", "other": "Pick one"
            }})
        );
        let sent: Value = serde_json::from_str(task_result(&key, "FAKE-TASK").expose()).unwrap();
        assert_eq!(
            sent,
            json!({ "clientKey": "FAKE-KEY", "taskId": "FAKE-TASK" })
        );
        assert_eq!(
            task_id(r#"{"errorId":0,"taskId":"FAKE-TASK"}"#).as_deref(),
            Some("FAKE-TASK")
        );
        assert_eq!(task_id(r#"{"errorId":1,"errorCode":"ERROR"}"#), None);
    }

    #[test]
    fn replies() {
        use ProviderAnswer as A;
        for (reply, expected) in [
            (
                r#"{"errorId":0,"status":"ready","solution":{"index":4}}"#,
                A::Index(4),
            ),
            (r#"{"errorId":0,"status":"processing"}"#, A::Processing),
            (r#"{"errorId":0,"status":"ready","solution":{}}"#, A::Failed),
            (r#"{"errorId":1,"status":"fail"}"#, A::Failed),
            (r#"{"status":"ready","solution":{"index":1}}"#, A::Failed),
            ("nonsense", A::Failed),
        ] {
            assert_eq!(answer(reply), expected, "{reply}");
        }
    }
}
