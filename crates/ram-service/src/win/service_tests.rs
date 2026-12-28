use std::fs;

use super::*;
use crate::protocol::AppControl;
use crate::win::session::ConsoleApp;

#[test]
fn a_missing_app_does_not_stop_the_service_but_is_never_started() {
    let folder = tempfile::tempdir().unwrap();
    let folders = Folders {
        program: folder.path().to_owned(),
        data: folder.path().to_owned(),
    };
    let config = Config {
        app: folder.path().join("suigin-app.exe"),
        owner: "S-1-0-0".to_owned(),
    };
    fs::write(folders.config(), serde_json::to_vec(&config).unwrap()).unwrap();
    fs::write(folders.token(), [7; TOKEN_BYTES]).unwrap();
    let (read, token) = installed(&folders).unwrap();
    assert_eq!((&read, token.len()), (&config, TOKEN_BYTES));
    assert_eq!(
        ConsoleApp(read).start(),
        Err("the app did not pass its check")
    );
}
