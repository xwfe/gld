use std::process::{Command, Stdio};

pub fn in_isolated_home(test: &str, run: impl FnOnce()) {
    const CHILD: &str = "GLD_TEST_ISOLATED_HOME_CHILD";
    if std::env::var(CHILD).as_deref() == Ok(test) {
        run();
        return;
    }

    // 路径按进程缓存：给子进程独立的目录，不改并行测试进程的环境。
    let home = tempfile::tempdir().expect("isolated GLD_HOME");
    let home_path = home.path().canonicalize().expect("absolute GLD_HOME");
    let output = Command::new(std::env::current_exe().expect("test executable"))
        .args(["--exact", test, "--nocapture"])
        .env("GLD_HOME", home_path)
        .env(CHILD, test)
        .stdin(Stdio::null())
        .output()
        .expect("start isolated test");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains(test),
        "isolated test failed: {}\nstdout:\n{stdout}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr),
    );
}
