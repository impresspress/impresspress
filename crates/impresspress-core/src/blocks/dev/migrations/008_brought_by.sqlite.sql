-- The generation that brought the site a generation is of.
--
-- Another site can take the place of the one in a workspace, and somebody can go
-- back. So each generation says which site it is a version of: `brought_by` is the
-- id of the one that this site came with, and NULL is the site that the workspace
-- began with. Every row from before this column is of that one. The row it names
-- can be gone: it is only ever compared.
ALTER TABLE impresspress__dev__generations ADD COLUMN brought_by TEXT;
