/// What the delivered orders brought in, in toman (the price the customer paid, at that day's rate); TON's nano and the
/// Stars are the second word of `ref`
#[derive(Default, Debug, PartialEq)]
pub(crate) struct Revenue {
    pub count: i64,
    pub card: i64,
    pub ton: i64,
    pub ton_nano: u64,
    pub stars: i64,
    pub star_count: i64,
}

impl Revenue {
    pub fn toman(&self) -> i64 {
        self.card + self.ton + self.stars
    }
}

pub(crate) fn revenue(db: &crate::db::Db) -> Revenue {
    let rows: Vec<(String, String, String)> = db.with(|c| {
        let Ok(mut st) = c.prepare("SELECT COALESCE(method,''), COALESCE(amount,''), COALESCE(ref,'') FROM orders WHERE status='done'") else { return vec![] };
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map(|it| it.filter_map(|x| x.ok()).collect()).unwrap_or_default()
    });
    let mut r = Revenue::default();
    for (m, amount, rf) in rows {
        r.count += 1;
        let t = amount.trim().parse::<f64>().unwrap_or(0.0);
        let second = rf.split_whitespace().nth(1).unwrap_or("");
        match m.as_str() {
            "ton" => {
                r.ton += t as i64;
                r.ton_nano += second.parse::<u64>().unwrap_or(0);
            }
            "stars" => {
                r.stars += t as i64;
                r.star_count += second.parse::<i64>().unwrap_or(0);
            }
            _ => r.card += t as i64,
        }
    }
    r
}
