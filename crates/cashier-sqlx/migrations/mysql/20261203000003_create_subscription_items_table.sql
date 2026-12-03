create table subscription_items (
    id bigint unsigned not null auto_increment primary key,
    subscription_id bigint unsigned not null,
    stripe_id varchar(255) not null,
    stripe_product varchar(255) not null,
    stripe_price varchar(255) not null,
    meter_id varchar(255) null,
    quantity int null,
    meter_event_name varchar(255) null,
    created_at timestamp null,
    updated_at timestamp null,
    unique index subscription_items_stripe_id_unique (stripe_id),
    index subscription_items_subscription_id_stripe_price_index (subscription_id, stripe_price)
) default charset utf8mb4 collate utf8mb4_unicode_ci;
