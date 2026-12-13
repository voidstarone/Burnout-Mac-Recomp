//! A whole lobby connection over an arbitrary byte stream: it must end without
//! panicking, answer `skey` and `news` at most once, and answer `sele` only
//! after `news`.
#![no_main]

use libfuzzer_sys::fuzz_target;
use paradise_server::lobby::connection::{serve, ConnectionLimits, Direction};
use paradise_server::lobby::fields::FieldLimits;
use paradise_server::lobby::friend_messages::{FFLU, FUP, FUPD};
use paradise_server::lobby::messages::{BuddyTarget, ACCT, AUTH, FGET, FUPR, NEWS, PERS, SELE, SKEY};
use paradise_server::accounts::MemoryAccounts;
use paradise_server::lobby::session::{LobbyServices, LobbySession};
use paradise_server::login_guard::LoginGuard;
use paradise_server::throttle::SystemClock;
use std::sync::Arc;
use paradise_server::random::FixedEntropy;
use std::io::{self, Cursor, Read, Write};

struct Stream {
    input: Cursor<Vec<u8>>,
    output: Vec<u8>,
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.input.read(buf)
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.output.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fuzz_target!(|data: &[u8]| {
    let accounts: Arc<dyn paradise_server::accounts::AccountStore> = Arc::new(MemoryAccounts::new(FixedEntropy(4)));
    let mailboxes = Arc::new(paradise_server::lobby::mailboxes::Mailboxes::default());
    let friends = paradise_server::lobby::friend_service::FriendService::new(
        accounts.clone(),
        Arc::new(paradise_server::friends::MemoryFriends::default()),
        Arc::new(paradise_server::lobby::friend_activity::FriendActivity::default()),
        mailboxes.clone(),
    );
    let mut session = LobbySession::new(
        FixedEntropy(3),
        FieldLimits::default(),
        LobbyServices {
            accounts,
            news: None,
            friends,
            logins: Arc::new(LoginGuard::standard(SystemClock)),
            signups: Arc::new(paradise_server::signups::SignupLimit::new(Default::default(), SystemClock)),
            login_tokens: Arc::new(paradise_server::login_tokens::MemoryLoginTokens::new(FixedEntropy(5))),
            wall_clock: Arc::new(paradise_server::clock::SystemWallClock),
            buddy: BuddyTarget { address: std::net::Ipv4Addr::LOCALHOST, port: 13505 },
            settings: Arc::new(paradise_server::settings::MemorySettings::default()),
            games: Arc::new(paradise_server::games::GameDirectory::default()),
            mailboxes,
            relay: Arc::new(paradise_server::relay::Relay::new(Default::default(), Default::default())),
            server_seat: paradise_server::lobby::game_messages::ServerSeat {
                user_id: 0x7fff_0000,
                address: std::net::Ipv4Addr::LOCALHOST,
            },
        },
        std::net::Ipv4Addr::LOCALHOST.into(),
    );
    let mut stream = Stream { input: Cursor::new(data.to_vec()), output: Vec::new() };
    let (mut skey, mut news) = (0, 0);
    serve(&mut stream, &mut session, &ConnectionLimits::default(), &mut |direction, packet| {
        if direction != Direction::Out {
            return;
        }
        match packet.command {
            SKEY => skey += 1,
            NEWS => news += 1,
            SELE | ACCT | AUTH | PERS | FGET | FUPR | FUPD | FFLU | FUP => assert_eq!(news, 1, "answered before the handshake"),
            other => panic!("unexpected reply {other}"),
        }
    });
    assert!(skey <= 1 && news <= 1);
});
