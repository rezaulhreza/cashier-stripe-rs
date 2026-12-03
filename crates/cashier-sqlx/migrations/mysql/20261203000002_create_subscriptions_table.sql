create table subscriptions (
    id bigint unsigned not null auto_increment primary key,
    user_id bigint unsigned not null,
    type varchar(255) not null,
    stripe_id varchar(255) not null,
    stripe_status varchar(255) not null,
    stripe_price varchar(255) null,
    quantity int null,
    trial_ends_at timestamp null,
    ends_at timestamp null,
    created_at timestamp null,
    updated_at timestamp null,
    unique index subscriptions_stripe_id_unique (stripe_id),
    index subscriptions_user_id_stripe_status_index (user_id, stripe_status)
) default charset utf8mb4 collate utf8mb4_unicode_ci;
