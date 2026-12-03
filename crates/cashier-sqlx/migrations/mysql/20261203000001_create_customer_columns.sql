alter table users
    add column stripe_id varchar(255) null,
    add column pm_type varchar(255) null,
    add column pm_last_four varchar(4) null,
    add column trial_ends_at timestamp null,
    add index users_stripe_id_index (stripe_id);
