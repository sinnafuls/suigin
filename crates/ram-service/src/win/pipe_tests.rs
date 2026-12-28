use ram_core::remote::Status;

use super::*;
use crate::protocol::Action;

fn request() -> Request {
    Request {
        token: "FAKE".to_owned(),
        command_id: "1".to_owned(),
        action: Action::Status,
    }
}

#[tokio::test]
async fn one_request_gets_one_answer_and_a_second_holder_is_refused() {
    let name = format!(r"\\.\pipe\SuiginTest-{}", uuid::Uuid::new_v4());
    let user = crate::win::security::current_user().unwrap();
    let access = format!("D:P(A;;GA;;;{user})");
    let server = listen(&name, &access).unwrap();
    assert!(listen(&name, &access).is_err(), "the name is taken");
    let (stop, stopping) = watch::channel(false);
    let serving = tokio::spawn(serve(server, stopping, |bytes| Answer {
        status: Status::Ok,
        detail: format!("{} bytes", bytes.len()),
    }));
    for _ in 0..2 {
        // Between connections the pipe is busy for a moment.
        let answer = loop {
            match exchange(&name, &request(), Some(std::process::id())).await {
                Ok(answer) => break answer,
                Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        };
        assert_eq!(answer.status, Status::Ok);
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    let wrong = exchange(&name, &request(), Some(std::process::id() + 1)).await;
    assert!(wrong.unwrap_err().contains("Nothing was sent"));
    stop.send(true).unwrap();
    serving.await.unwrap();
}

#[tokio::test]
async fn a_taken_name_is_waited_out() {
    let name = format!(r"\\.\pipe\SuiginTest-{}", uuid::Uuid::new_v4());
    let user = crate::win::security::current_user().unwrap();
    let access = format!("D:P(A;;GA;;;{user})");
    let holder = listen(&name, &access).unwrap();
    let (stop, mut stopping) = watch::channel(false);
    let pause = Duration::from_millis(10);
    let mut said = false;
    let freed = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        drop(holder);
    };
    let waiting = listen_when_free(&name, &access, pause, &mut stopping, || said = true);
    let (server, ()) = tokio::join!(waiting, freed);
    assert!(server.is_some() && said);
    // Still taken, by the one just made, and then told to stop.
    let told = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        stop.send(true).unwrap();
    };
    let waiting = listen_when_free(&name, &access, pause, &mut stopping, || {});
    let (none, ()) = tokio::join!(waiting, told);
    assert!(none.is_none());
}

/// Windows accepts each access list as written. Applying the file ones needs
/// an administrator, so that is a manual test.
#[test]
fn every_access_list_is_one_windows_understands() {
    use crate::win::security::{Descriptor, FOLDER, ONLY_ADMINS};
    for sddl in [ACCESS, FOLDER, ONLY_ADMINS] {
        assert!(Descriptor::new(sddl).is_ok(), "{sddl}");
        // Only the folder lets users in, and only to read.
        assert_eq!(sddl.contains(";BU)"), sddl == FOLDER);
    }
}
