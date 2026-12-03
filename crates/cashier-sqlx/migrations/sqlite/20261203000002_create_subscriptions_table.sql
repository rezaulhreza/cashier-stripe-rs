create table subscriptions (
    id integer primary key autoincrement not null,
    user_id integer not null,
    type varchar not null,
    stripe_id varchar not null,
    stripe_status varchar not null,
    stripe_price varchar null,
    quantity integer null,
    trial_ends_at datetime null,
    ends_at datetime null,
    created_at datetime null,
    updated_at datetime null
);
create index subscriptions_user_id_stripe_status_index on subscriptions (user_id, stripe_status);
create unique index subscriptions_stripe_id_unique on subscriptions (stripe_id);
