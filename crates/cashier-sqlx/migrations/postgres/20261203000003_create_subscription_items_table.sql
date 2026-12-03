create table subscription_items (
    id bigserial primary key,
    subscription_id bigint not null,
    stripe_id varchar(255) not null,
    stripe_product varchar(255) not null,
    stripe_price varchar(255) not null,
    meter_id varchar(255) null,
    quantity integer null,
    meter_event_name varchar(255) null,
    created_at timestamp(0) without time zone null,
    updated_at timestamp(0) without time zone null
);
create index subscription_items_subscription_id_stripe_price_index on subscription_items (subscription_id, stripe_price);
alter table subscription_items add constraint subscription_items_stripe_id_unique unique (stripe_id);
