alter table users add column stripe_id varchar(255) null;
alter table users add column pm_type varchar(255) null;
alter table users add column pm_last_four varchar(4) null;
alter table users add column trial_ends_at timestamp(0) without time zone null;
create index users_stripe_id_index on users (stripe_id);
