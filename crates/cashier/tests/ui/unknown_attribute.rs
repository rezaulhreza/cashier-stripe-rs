use cashier::Billable;

#[derive(Billable)]
struct User {
    id: i64,
    #[billable(address)]
    street: String,
    stripe_id: Option<String>,
}

fn main() {}
