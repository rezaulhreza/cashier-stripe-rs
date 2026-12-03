create table subscription_items (
    id integer primary key autoincrement not null,
    subscription_id integer not null,
    stripe_id varchar not null,
    stripe_product varchar not null,
    stripe_price varchar not null,
    meter_id varchar null,
    quantity integer null,
    meter_event_name varchar null,
    created_at datetime null,
    updated_at datetime null
);
create index subscription_items_subscription_id_stripe_price_index on subscription_items (subscription_id, stripe_price);
create unique index subscription_items_stripe_id_unique on subscription_items (stripe_id);
