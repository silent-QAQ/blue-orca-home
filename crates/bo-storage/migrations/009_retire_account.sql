DROP TABLE account_secrets;
DELETE FROM app_settings
WHERE key IN ('account_profile_json', 'account_server', 'account_selected_group');
