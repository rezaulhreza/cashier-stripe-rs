use cashier::Billable;

#[derive(Billable)]
struct User {
    id: i64,
    email: String,
}

fn main() {}
