//! The multi-instance helper of another maker.

use super::*;
use crate::Helper;

async fn with_helper(multi: bool, path: &std::path::Path) -> Rig {
    let rig = Rig::new(multi).await;
    let mut settings = rig.engine.settings().unwrap();
    settings.launch.multi_instance_helper = Some(path.to_owned());
    settings.watch.scan_interval = std::time::Duration::from_secs(600);
    rig.engine.set_settings(settings).await.unwrap();
    rig
}

fn notices(rig: &mut Rig) -> usize {
    let mut count = 0;
    while let Ok(event) = rig.events.try_recv() {
        count += usize::from(matches!(
            &event,
            Event::Notice { message, .. } if message.contains("helper")
        ));
    }
    count
}

#[tokio::test]
async fn it_is_said_once_and_started_only_when_asked() {
    let folder = tempfile::tempdir().unwrap();
    let program = folder.path().join("helper.exe");
    std::fs::write(&program, b"fake").unwrap();
    let mut rig = with_helper(true, &program).await;
    for _ in 0..3 {
        rig.engine.scan(NOW).await.unwrap();
    }
    assert_eq!(rig.engine.helper(), Some(Helper::Stopped));
    assert_eq!(notices(&mut rig), 1);
    assert!(rig.processes.programs.lock().unwrap().is_empty());
    rig.engine.start_helper().await.unwrap();
    rig.engine.start_helper().await.unwrap();
    assert_eq!(*rig.processes.programs.lock().unwrap(), [program]);
}

#[tokio::test]
async fn a_missing_file_or_a_script_is_never_started() {
    let folder = tempfile::tempdir().unwrap();
    let script = folder.path().join("helper.bat");
    std::fs::write(&script, b"fake").unwrap();
    for path in [script, folder.path().join("gone.exe")] {
        let mut rig = with_helper(true, &path).await;
        rig.engine.scan(NOW).await.unwrap();
        assert_eq!(rig.engine.helper(), Some(Helper::Missing));
        assert_eq!(notices(&mut rig), 1);
        assert!(rig.engine.start_helper().await.is_err());
        assert!(rig.processes.programs.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn it_is_not_looked_for_without_multi_instance() {
    let mut rig = with_helper(false, std::path::Path::new(r"C:\fake\helper.exe")).await;
    rig.engine.scan(NOW).await.unwrap();
    assert_eq!(rig.engine.helper(), None);
    assert_eq!(notices(&mut rig), 0);
}
