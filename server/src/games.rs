//! Online games (Freeburn sessions) the server keeps: who is in which game.
//!
//! The game runs in "GPS" mode (`GPS=1` in `gqwk`): games are created on the
//! server with `gpsc`, and the server, not the players, owns each game. The
//! server takes part in every game as a bot participant whose persona begins
//! with `@` (the game skips such participants when it looks for players,
//! 0x00882290) and names it the game's `HOST`; the player that runs the
//! session for the others is the `GPSHOST`.
//!
//! This module knows nothing of the wire format: `lobby::game_messages`
//! turns a [`GameView`] into the `+mgm` push.

use crate::accounts::UserId;
use std::collections::BTreeMap;
use std::fmt;
use std::net::Ipv4Addr;
use std::sync::Mutex;

/// A game's number on this server. Never reused while the server runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GameId(u32);

impl GameId {
    pub fn get(self) -> u32 {
        self.0
    }
}

impl fmt::Display for GameId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// Most players in one game: the game's record holds nine participants
/// (0x00885380 reads them into a 0xD28-byte record without a bound check),
/// one of which is the server's bot.
pub const MAX_PLAYERS: usize = 8;

/// One player in a game.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Player {
    pub user_id: UserId,
    pub persona: String,
    /// The address the server sees the player's connection come from.
    pub address: Ipv4Addr,
    /// The address the player reported for itself (`addr`).
    pub local_address: Ipv4Addr,
    /// The player's own entry, as sent (`USERPARAMS`, `USERFLAGS`).
    pub params: Vec<u8>,
    pub flags: u32,
}

/// What the creator asked for (`gpsc`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameSettings {
    pub name: String,
    pub params: Vec<u8>,
    pub min_size: u8,
    pub max_size: u8,
    pub custom_flags: u32,
    pub system_flags: u32,
    pub private: bool,
    pub seed: u32,
    /// A password to join; empty for none.
    pub password: Vec<u8>,
}

/// A game as the players see it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameView {
    pub id: GameId,
    pub settings: GameSettings,
    /// Players in the order they joined; the first is the session host.
    pub players: Vec<Player>,
}

impl GameSettings {
    /// At least one player, and no more than the server allows.
    fn sizes_ok(&self) -> bool {
        (1..=self.max_size).contains(&self.min_size) && usize::from(self.max_size) <= MAX_PLAYERS + 1
    }
}

impl GameView {
    /// The player that runs the session (`GPSHOST`).
    pub fn session_host(&self) -> &Player {
        &self.players[0]
    }
}

/// Why a game request failed. Each maps to an error code the game knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameError {
    /// The player is already in a game.
    AlreadyInGame,
    /// The settings are not acceptable (sizes out of range).
    BadSettings,
    /// Only the session host may change the game.
    NotHost,
    /// No open game matched.
    NotFound,
}

impl fmt::Display for GameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            GameError::AlreadyInGame => "already in a game",
            GameError::BadSettings => "bad game settings",
            GameError::NotFound => "no game found",
            GameError::NotHost => "not the session host",
        })
    }
}

impl std::error::Error for GameError {}

#[derive(Default)]
struct State {
    next_id: u32,
    games: BTreeMap<GameId, GameView>,
}

impl State {
    fn game_of(&self, user: UserId) -> Option<GameId> {
        self.games.values().find(|game| game.players.iter().any(|p| p.user_id == user)).map(|game| game.id)
    }
}

/// Every game on the server. Shared by all lobby connections.
#[derive(Default)]
pub struct GameDirectory {
    state: Mutex<State>,
}

impl GameDirectory {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Creates a game with `creator` as its only player and session host.
    pub fn create(&self, creator: Player, settings: GameSettings) -> Result<GameView, GameError> {
        if !settings.sizes_ok() {
            return Err(GameError::BadSettings);
        }
        let mut state = self.state();
        if state.game_of(creator.user_id).is_some() {
            return Err(GameError::AlreadyInGame);
        }
        state.next_id += 1;
        let id = GameId(state.next_id);
        let game = GameView { id, settings, players: vec![creator] };
        state.games.insert(id, game.clone());
        Ok(game)
    }

    /// Joins the oldest public game without a password that has room.
    pub fn quick_join(&self, player: Player) -> Result<GameView, GameError> {
        let mut state = self.state();
        if state.game_of(player.user_id).is_some() {
            return Err(GameError::AlreadyInGame);
        }
        let open = state.games.values_mut().find(|game| {
            let room = game.players.len() < MAX_PLAYERS.min(usize::from(game.settings.max_size).saturating_sub(1));
            room && !game.settings.private && game.settings.password.is_empty()
        });
        let game = open.ok_or(GameError::NotFound)?;
        game.players.push(player);
        Ok(game.clone())
    }

    /// Takes `user` out of its game, if any. The game ends when its last
    /// player leaves; otherwise the next player becomes the session host.
    /// Returns the game as it is afterwards, `None` if it ended or the user
    /// was in none.
    pub fn leave(&self, user: UserId) -> Option<GameView> {
        let mut state = self.state();
        let id = state.game_of(user)?;
        let game = state.games.get_mut(&id).expect("game_of found it");
        game.players.retain(|p| p.user_id != user);
        if game.players.is_empty() {
            state.games.remove(&id);
            return None;
        }
        Some(game.clone())
    }

    /// Replaces the settings of game `id`, which `host` must be running.
    /// Returns the game as it is afterwards.
    pub fn change_settings(&self, host: UserId, id: GameId, settings: GameSettings) -> Result<GameView, GameError> {
        if !settings.sizes_ok() {
            return Err(GameError::BadSettings);
        }
        let mut state = self.state();
        let game = state.games.get_mut(&id).ok_or(GameError::NotFound)?;
        if game.session_host().user_id != host {
            return Err(GameError::NotHost);
        }
        game.settings = settings;
        Ok(game.clone())
    }

    /// The game `user` is in.
    pub fn game_of(&self, user: UserId) -> Option<GameView> {
        let state = self.state();
        state.game_of(user).and_then(|id| state.games.get(&id).cloned())
    }

    pub fn len(&self) -> usize {
        self.state().games.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(id: u32, name: &str) -> Player {
        Player {
            user_id: UserId::new(id).unwrap(),
            persona: name.into(),
            address: Ipv4Addr::LOCALHOST,
            local_address: Ipv4Addr::LOCALHOST,
            params: b"PUSCC01".to_vec(),
            flags: 0,
        }
    }

    fn settings() -> GameSettings {
        GameSettings {
            name: "rat".into(),
            params: b",,,d800b87".to_vec(),
            min_size: 2,
            max_size: 9,
            custom_flags: 413345024,
            system_flags: 64,
            private: false,
            seed: 0,
            password: Vec::new(),
        }
    }

    #[test]
    fn quick_join_finds_an_open_game_or_nothing() {
        let games = GameDirectory::default();
        assert_eq!(games.quick_join(player(1, "a")), Err(GameError::NotFound));
        let created = games.create(player(1, "a"), settings()).unwrap();
        assert_eq!(created.session_host().persona, "a");
        let joined = games.quick_join(player(2, "b")).unwrap();
        assert_eq!(joined.id, created.id);
        assert_eq!(joined.players.len(), 2);
        assert_eq!(games.quick_join(player(2, "b")), Err(GameError::AlreadyInGame));
        assert_eq!(games.create(player(1, "a"), settings()), Err(GameError::AlreadyInGame));
    }

    #[test]
    fn full_private_and_locked_games_are_skipped() {
        let games = GameDirectory::default();
        games.create(player(1, "a"), GameSettings { max_size: 2, ..settings() }).unwrap();
        assert_eq!(games.quick_join(player(2, "b")), Err(GameError::NotFound), "full: one seat is the server's");
        games.create(player(3, "c"), GameSettings { private: true, ..settings() }).unwrap();
        games.create(player(4, "d"), GameSettings { password: b"pw".to_vec(), ..settings() }).unwrap();
        assert_eq!(games.quick_join(player(2, "b")), Err(GameError::NotFound));
    }

    #[test]
    fn host_passes_on_and_last_player_ends_the_game() {
        let games = GameDirectory::default();
        games.create(player(1, "a"), settings()).unwrap();
        games.quick_join(player(2, "b")).unwrap();
        let after = games.leave(UserId::new(1).unwrap()).unwrap();
        assert_eq!(after.session_host().persona, "b");
        assert_eq!(games.leave(UserId::new(2).unwrap()), None);
        assert!(games.is_empty());
        assert_eq!(games.leave(UserId::new(2).unwrap()), None, "not in a game");
    }

    #[test]
    fn rejects_impossible_sizes() {
        let games = GameDirectory::default();
        for (min_size, max_size) in [(0, 9), (3, 2), (2, 10)] {
            let bad = GameSettings { min_size, max_size, ..settings() };
            assert_eq!(games.create(player(1, "a"), bad), Err(GameError::BadSettings));
        }
    }
}
