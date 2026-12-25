\set ON_ERROR_STOP on
\getenv app_password MILESTONES_DB_PASSWORD
CREATE ROLE milestones LOGIN PASSWORD :'app_password';
ALTER SCHEMA public OWNER TO milestones;
GRANT CONNECT, CREATE ON DATABASE milestones TO milestones;
