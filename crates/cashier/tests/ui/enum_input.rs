use cashier::Billable;

#[derive(Billable)]
enum Account {
    Personal,
    Business,
}

fn main() {}
