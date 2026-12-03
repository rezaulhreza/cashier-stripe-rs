use cashier::Billable;

#[derive(Billable)]
struct User {
    user_id: i64,
    stripe_id: Option<String>,
}

fn main() {}
