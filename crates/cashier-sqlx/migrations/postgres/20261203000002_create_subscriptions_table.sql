create table subscriptions (
    id bigserial primary key,
    user_id bigint not null,
    type varchar(255) not null,
    stripe_id varchar(255) not null,
    stripe_status varchar(255) not null,
    stripe_price varchar(255) null,
    quantity integer null,
    trial_ends_at timestamp(0) without time zone null,
    ends_at timestamp(0) without time zone null,
    created_at timestamp(0) without time zone null,
    updated_at timestamp(0) without time zone null
);
create index subscriptions_user_id_stripe_status_index on subscriptions (user_id, stripe_status);
alter table subscriptions add constraint subscriptions_stripe_id_unique unique (stripe_id);
