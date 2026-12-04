/*
 * gRIP
 * Copyright (c) 2018 Alik Aslanyan <cplusplus256@gmail.com>
 * Copyright (c) 2026 MrCalvin
 *
 *
 *    This program is free software; you can redistribute it and/or modify it
 *    under the terms of the GNU General Public License as published by the
 *    Free Software Foundation; either version 3 of the License, or (at
 *    your option) any later version.
 *
 *    This program is distributed in the hope that it will be useful, but
 *    WITHOUT ANY WARRANTY; without even the implied warranty of
 *    MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the GNU
 *    General Public License for more details.
 *
 *    You should have received a copy of the GNU General Public License
 *    along with this program; if not, write to the Free Software Foundation,
 *    Inc., 59 Temple Place, Suite 330, Boston, MA  02111-1307  USA
 *
 *    In addition, as a special exception, the author gives permission to
 *    link the code of this program with the Half-Life Game Engine ("HL
 *    Engine") and Modified Game Libraries ("MODs") developed by Valve,
 *    L.L.C ("Valve").  You must obey the GNU General Public License in all
 *    respects for all of the code used other than the HL Engine and MODs
 *    from Valve.  If you modify this file, you may extend this exception
 *    to your version of the file, but you are not obligated to do so.  If
 *    you do not wish to do so, delete this exception statement from your
 *    version.
 *
 */

//! Needs internet access; run explicitly (`cargo test --test dns -- --ignored`),
//! ideally with a systemd-style resolv.conf mounted over /etc/resolv.conf.

use grip_rust::config::Config;
use grip_rust::http::{Body, Engine, Outcome, RequestSpec};
use std::time::{Duration, Instant};

#[test]
#[ignore = "needs internet access"]
fn resolves_real_hosts_through_the_system_resolver() {
    println!(
        "/etc/resolv.conf:\n{}",
        std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default()
    );
    let engine = Engine::new(&Config::default().http).unwrap();
    for (id, url) in ["https://example.com/", "https://github.com/"]
        .iter()
        .enumerate()
    {
        let _cancel = engine.submit(
            id as i32,
            0,
            RequestSpec {
                method: reqwest::Method::GET,
                url: url.parse().unwrap(),
                body: Body::empty(),
                headers: Default::default(),
                timeout: Some(Duration::from_secs(20)),
                save_to: None,
                parse_json: false,
            },
        );
        let start = Instant::now();
        let completion = loop {
            if let Some(c) = engine.try_recv() {
                break c;
            }
            assert!(start.elapsed() < Duration::from_secs(25));
            std::thread::sleep(Duration::from_millis(20));
        };
        match completion.outcome {
            Outcome::Response(r) => println!("{url}: HTTP {}", r.status),
            other => panic!("{url}: {other:?}"),
        }
    }
    engine.shutdown();
}
