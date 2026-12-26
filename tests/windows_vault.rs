use crate::vault;
use std::fs;

#[test]
fn private_acl_creation_refuses_inherited_permissions_and_reparse_points() {
    let base = std::env::temp_dir().join(format!("joblane-acl-{}", crate::state::id()));
    fs::create_dir(&base).unwrap();
    let broad = base.join("broad.key");
    fs::write(&broad, [7; 32]).unwrap();
    assert!(!vault::private_mode(&broad));
    assert!(vault::key(&broad).is_err());
    assert!(
        vault::private_dir(&base).is_err(),
        "an inherited directory must be refused"
    );
    let private = base.join("private");
    vault::private_dir(&private).unwrap();
    assert!(vault::private_mode(&private));
    let key = private.join("key");
    vault::write_private_new(&key, &[9; 32]).unwrap();
    assert!(vault::private_mode(&key));
    assert_eq!(vault::key(&key).unwrap(), [9; 32]);
    vault::write_private_replace(&key, &[8; 32]).unwrap();
    assert!(vault::private_mode(&key));
    assert_eq!(vault::key(&key).unwrap(), [8; 32]);
    let granted = std::process::Command::new("icacls")
        .arg(&key)
        .args(["/grant", "*S-1-1-0:(F)"])
        .output()
        .unwrap();
    assert!(granted.status.success());
    assert!(
        !vault::private_mode(&key),
        "an explicit Everyone ACE must be refused"
    );
    assert!(vault::key(&key).is_err());
    // A junction needs no developer-mode symlink privilege on Windows.
    let junction = base.join("junction");
    let result = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&junction)
        .arg(&private)
        .output()
        .unwrap();
    assert!(result.status.success());
    assert!(!vault::private_mode(&junction));
    assert!(vault::private_dir(&junction).is_err());
    fs::remove_dir(&junction).unwrap();
    fs::remove_dir_all(&base).unwrap();
}
