-- Conversion and vault deletion must agree on which accounts still depend on a vault.
-- Existing stranded accounts can be recovered from a server backup without blocking upgrades.
ALTER TABLE sealed_accounts
  ADD CONSTRAINT sealed_accounts_vault_fk FOREIGN KEY (owner_id)
  REFERENCES auth.vaults (user_id) NOT VALID;
