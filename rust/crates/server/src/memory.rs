//! Gives memory back to the system that nobody needs any more.

use fundb_mysql::session::Server;
use std::time::Duration;

const EVERY: Duration = Duration::from_secs(1);

/// What a session takes, about, besides what its statements keep.
const SESSION: i64 = 20 << 10;

/// It is not worth it for less.
const LEAST: i64 = 32 << 20;

/// Decides when to do it: once what is in use has fallen by a third, and has stopped falling.
#[derive(Default)]
struct Ebb {
    /// Since the last time.
    peak: i64,
    last: i64,
}

impl Ebb {
    fn is_over(&mut self, used: i64) -> bool {
        let falls = used < self.last - self.last / 50;
        self.last = used;
        self.peak = self.peak.max(used);
        let gone = self.peak - used;
        if falls || gone < LEAST.max(self.peak / 3) {
            return false;
        }
        self.peak = used;
        true
    }
}

/// Keeps an eye on the memory of a server, for ever.
pub async fn give_back(server: &Server) {
    let mut ebb = Ebb::default();
    loop {
        tokio::time::sleep(EVERY).await;
        let used = server.account.used()
            + server.db.meter().results()
            + server.db.meter().kept()
            + server.db.noted()
            + server.connections() as i64 * SESSION;
        if ebb.is_over(used) {
            let _ = tokio::task::spawn_blocking(trim).await;
        }
    }
}

/// Has the allocator give free pages back. That takes some milliseconds.
fn trim() {
    #[cfg(target_env = "gnu")]
    // SAFETY: the function has no conditions, and other threads may allocate meanwhile.
    unsafe {
        libc::malloc_trim(0);
    }
}

#[cfg(test)]
mod tests {
    use super::Ebb;

    #[test]
    fn waits_for_the_end_of_the_ebb() {
        let mut e = Ebb::default();
        let mut trims =
            |all: &[i64]| -> Vec<bool> { all.iter().map(|mb| e.is_over(mb << 20)).collect() };
        assert_eq!(trims(&[10, 900, 1000, 900]), [false; 4]);
        assert_eq!(
            trims(&[600, 300, 100, 100, 100]),
            [false, false, false, true, false]
        );
        assert_eq!(trims(&[130, 100, 100]), [false; 3]); // too little
        assert_eq!(trims(&[150, 100, 100]), [false, false, true]);
    }
}
