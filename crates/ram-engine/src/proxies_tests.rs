use super::*;

fn list() -> Vec<SecretString> {
    parse_list("a:1\nb:2\nc:3\nd:4").unwrap()
}

#[test]
fn each_mode_picks_as_it_says() {
    let list = list();
    let (one, two) = (AccountId::random(), AccountId::random());
    let mut state = State::default();
    let turns: Vec<_> = (0..5)
        .map(|_| state.order(&list, ProxyMode::RoundRobin, one)[0])
        .collect();
    assert_eq!(turns, [0, 1, 2, 3, 0]);
    assert_eq!(state.order(&list, ProxyMode::RoundRobin, one), [1, 2, 3]);

    let mut state = State::default();
    state.stuck.insert(two, list[2].clone());
    assert_eq!(state.order(&list, ProxyMode::Sticky, two)[0], 2);
    assert_eq!(state.order(&list, ProxyMode::Sticky, two)[0], 2);
    assert_eq!(state.order(&list, ProxyMode::Sticky, one)[0], 0);

    let mut state = State::default();
    let mut seen = [false; 4];
    for _ in 0..200 {
        seen[state.order(&list, ProxyMode::Random, one)[0]] = true;
    }
    assert_eq!(seen, [true; 4]);
}

#[test]
fn dead_proxies_come_last() {
    let list = list();
    let mut state = State {
        dead: vec![list[0].clone(), list[1].clone()],
        ..State::default()
    };
    let order = state.order(&list, ProxyMode::RoundRobin, AccountId::random());
    assert_eq!(order, [2, 3, 0]);
}

#[test]
fn a_proxy_is_shown_without_its_password() {
    assert_eq!(shown("socks5://FAKE:FAKE@host:1"), "host:1");
    assert_eq!(shown("http://host:2"), "host:2");
}
