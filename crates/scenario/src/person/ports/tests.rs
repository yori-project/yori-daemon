use super::*;

#[test]
fn a_server_is_read_from_what_it_said_behind_a_prompt() {
    let screen = "$ yori-fake-server &\n$ fake server 4242 listening on 127.0.0.1:38017   \n$ ";
    assert_eq!(server_on(screen).unwrap(), StartedServer { pid: 4242, port: 38017 });
}

#[test]
fn a_screen_where_no_server_said_it_listens_is_an_error() {
    assert!(server_on("$ yori-fake-server &\n").is_err());
    assert!(server_on("fake server x listening on 127.0.0.1:80").is_err());
}
