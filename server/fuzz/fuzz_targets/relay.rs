//! Relay datagrams: any bytes from any sender must be dropped or forwarded
//! without panicking, and a forward never goes to the sender's own player.
#![no_main]

use libfuzzer_sys::fuzz_target;
use paradise_server::accounts::UserId;
use paradise_server::games::{GameDirectory, GameSettings, Player};
use paradise_server::relay::{Relay, RelayLimits, Ticket, TICKET_LEN};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

fn player(id: u32) -> Player {
    Player {
        user_id: UserId::new(id).unwrap(),
        persona: format!("p{id}"),
        address: Ipv4Addr::LOCALHOST,
        local_address: Ipv4Addr::LOCALHOST,
        params: Vec::new(),
        flags: 0,
    }
}

fuzz_target!(|data: &[u8]| {
    let games = Arc::new(GameDirectory::default());
    let settings = GameSettings {
        name: "g".into(),
        params: Vec::new(),
        min_size: 2,
        max_size: 9,
        custom_flags: 0,
        system_flags: 0,
        private: false,
        seed: 0,
        password: Vec::new(),
    };
    games.create(player(1), settings).unwrap();
    games.quick_join(player(2)).unwrap();
    let relay = Relay::new(games, RelayLimits::default());
    relay.issue(Ticket([1; TICKET_LEN]), UserId::new(1).unwrap());
    relay.issue(Ticket([2; TICKET_LEN]), UserId::new(2).unwrap());
    let first: SocketAddr = ([127, 0, 0, 1], 1000).into();
    let second: SocketAddr = ([127, 0, 0, 1], 2000).into();
    // Register the second player's endpoint, then send the fuzz input from the first.
    let _ = relay.handle(second, data);
    if let Ok(forward) = relay.handle(first, data) {
        assert_ne!(forward.to, first, "never back to the sender");
    }
});
