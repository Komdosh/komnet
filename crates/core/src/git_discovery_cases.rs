use super::*;

#[test]
fn k353_git_without_shell_path() {
    let absent = "/nonexistent";
    let paths = git_candidates(String::new());
    let git = resolve_git(&paths, absent).unwrap();
    assert!(Path::new(git).is_absolute());
    let result = Command::new(git)
        .env("PATH", absent)
        .arg("--version")
        .output()
        .unwrap();
    assert!(result.status.success());
    assert!(result.stdout.starts_with(b"git version"));
}

#[test]
fn k354_missing_git_diagnostic() {
    let e = resolve_git(
        &["git".to_owned(), "/nonexistent/git".to_owned()],
        "/nonexistent",
    )
    .unwrap_err();
    assert_eq!(error_code(&e), "GIT_NOT_FOUND");
    let message = e.to_string();
    for clue in ["PATH=/nonexistent", "KOMNET_GIT=", "komnet doctor"] {
        assert!(message.contains(clue), "{message}");
    }
}
