create sequence s start with 5 increment by 2 maxvalue 100 cycle
select sequence_name, data_type, numeric_precision, numeric_precision_radix, numeric_scale, start_value, minimum_value, maximum_value, increment, cycle_option from information_schema.sequences where sequence_schema = database()
