alter table users add column stripe_id varchar null;
alter table users add column pm_type varchar null;
alter table users add column pm_last_four varchar null;
alter table users add column trial_ends_at datetime null;
create index users_stripe_id_index on users (stripe_id);
