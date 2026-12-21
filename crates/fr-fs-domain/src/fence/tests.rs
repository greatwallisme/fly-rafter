use super::is_path_under;

/// A root spelled with a trailing separator must not gain a second one:
/// `"//"` matches nothing, which would refuse every path under `/`.
#[test]
fn the_root_separator_is_not_doubled() {
    assert!(
        is_path_under("/home/me/x.txt", "/"),
        "under the filesystem root"
    );
    assert!(
        is_path_under("/srv/data/x.txt", "/"),
        "any absolute path under /"
    );
    assert!(is_path_under("/", "/"), "the root contains itself");
    assert!(
        is_path_under("/srv/data/x.txt", "/srv/"),
        "a trailing separator root"
    );
    assert!(
        is_path_under("/srv/", "/srv/"),
        "a trailing separator root contains itself"
    );
    assert!(
        !is_path_under("/srvx/data", "/srv"),
        "a sibling prefix is not containment"
    );
    assert!(
        !is_path_under("/etc/passwd", "/srv"),
        "an unrelated absolute path is refused"
    );
}
