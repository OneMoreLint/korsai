/// Reads the retry budget.
pub fn retries() -> usize {
    // TODO: read the budget from the environment
    std::env::args().count()
}

pub struct Answer;

impl Answer {
    pub const BASE: u32 = 40; /* the base the protocol fixes */
    pub fn answer(&self, question: &str) -> u32 {
        0
    }

    /*
       Placeholder until the oracle service exists.
    */
    pub fn oracle(&self, question: &str) -> u32 {
        0
    }
}

fn main() {
    println!("{}", retries());
    println!("{}", Answer.answer("why") + Answer::BASE);
    println!("{}", Answer.oracle("who"));
}
