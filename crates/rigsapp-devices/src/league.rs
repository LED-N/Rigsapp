//! Asks League of Legends for the match being played. The game answers on this PC only, to any program,
//! while a match lasts ("Live Client Data", documented by Riot): nothing is read in its memory, nothing
//! is changed. What the answer means: [`rigsapp_core::matches::league`].

use std::net::{Ipv4Addr, SocketAddrV4};

use rigsapp_core::matches::league::Match;

use crate::lamps::http::{Http, Trust};

const PORT: u16 = 2999;
const EVERYTHING: &str = "/liveclientdata/allgamedata";

pub struct Reader {
    http: Http,
    last: Option<Match>,
}

impl Default for Reader {
    fn default() -> Self {
        // Its certificate is the game's own, vouched for by nobody. It is this very PC that answers, and
        // nothing secret is said.
        Self::at(SocketAddrV4::new(Ipv4Addr::LOCALHOST, PORT), Trust::FirstSight)
    }
}

impl Reader {
    fn at(address: SocketAddrV4, trust: Trust) -> Self {
        Self {
            http: Http::new(address, trust),
            last: None,
        }
    }

    /// The match now. `Ok(None)`: the game is there without a match of the user's (it loads, or they watch
    /// somebody else's). An error: nobody answers.
    pub fn read(&mut self) -> Result<Option<Match>, String> {
        let answer = self
            .http
            .request("GET", EVERYTHING, None, None)
            .map_err(|error| error.to_string())?;
        self.last = (answer.status == 200)
            .then(|| Match::read(&answer.body, self.last.as_ref()))
            .flatten();
        Ok(self.last.clone())
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::thread;

    use super::*;

    const ANSWER: &str = r#"{"activePlayer":{"riotId":"Moi#EUW","currentGold":500.0,"championStats":{"currentHealth":50.0,"maxHealth":100.0}},
        "allPlayers":[{"riotId":"Moi#EUW","team":"ORDER","isDead":false,"championName":"Ahri"}],
        "events":{"Events":[]},"gameData":{"gameMode":"CLASSIC","gameTime":61.5}}"#;

    /// A game that loads, then plays, then is gone.
    #[test]
    fn asks_a_game_from_its_loading_to_its_end() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let game = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut stream = BufReader::new(stream);
            for (status, body) in [
                ("404 Not Found", r#"{"errorCode":"RESOURCE_NOT_FOUND"}"#),
                ("200 OK", ANSWER),
            ] {
                let mut line = String::new();
                stream.read_line(&mut line).unwrap();
                assert!(line.starts_with("GET /liveclientdata/allgamedata "), "{line}");
                while line.trim() != "" {
                    line.clear();
                    stream.read_line(&mut line).unwrap();
                }
                write!(
                    stream.get_mut(),
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        let mut reader = Reader::at(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port), Trust::Plain);
        assert_eq!(reader.read(), Ok(None));
        let read = reader.read().unwrap().unwrap();
        assert_eq!((read.time, read.gold, read.champion.as_str()), (61_500, 500, "Ahri"));
        game.join().unwrap();
        assert!(reader.read().is_err());
    }
}
