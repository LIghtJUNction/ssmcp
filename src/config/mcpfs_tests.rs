use super::{Config, environment::Environment};
use std::path::{Path, PathBuf};

#[test]
fn mcpfs_resolves_relative_directory_and_remains_optional() {
    let source = Path::new("/tmp/ssmcp-config/config.toml");
    let config = Config::load_contents(
        source,
        "[mcpfs]\ndirectory = 'mounts'",
        Environment::default(),
    )
    .unwrap();
    assert_eq!(
        config.mcpfs_directory("tester@localhost").unwrap(),
        Some(PathBuf::from("/tmp/ssmcp-config/mounts"))
    );
    let legacy = Config::load_contents(source, "", Environment::default()).unwrap();
    assert_eq!(legacy.mcpfs_directory("tester@localhost").unwrap(), None);
}

#[test]
fn mcpfs_requires_explicit_target_for_multiple_publishers() {
    let source = Path::new("/tmp/config.toml");
    let ambiguous =
        "[background]\ntargets = ['tester@one', 'tester@two']\n[mcpfs]\ndirectory = '/tmp/mcp'";
    assert!(
        Config::parse(source, ambiguous)
            .err()
            .unwrap()
            .to_string()
            .contains("[mcpfs].target")
    );
    let configured =
        format!("{ambiguous}\ntarget = 'second'\n[hosts.'tester@two']\nalias = 'second'");
    let config = Config::load_contents(source, &configured, Environment::default()).unwrap();
    assert_eq!(config.mcpfs_directory("tester@one").unwrap(), None);
    assert_eq!(
        config.mcpfs_directory("tester@two").unwrap(),
        Some(PathBuf::from("/tmp/mcp"))
    );
    for invalid in [
        "[mcpfs]\ndirectory = ''",
        "[mcpfs]\ndirecotry = '/tmp/mcp'",
        "[mcpfs]\ndirectory = '/tmp/mcp'\ntarget = 'missing'",
    ] {
        assert!(Config::parse(source, invalid).is_err());
    }
}
