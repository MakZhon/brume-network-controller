PRAGMA application_id = 1112425265;
CREATE TABLE services (
 id TEXT NOT NULL PRIMARY KEY CHECK(length(id) BETWEEN 1 AND 48 AND id NOT GLOB '*[^A-Za-z0-9_-]*'),
 name TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 80),
 ordinal INTEGER NOT NULL
) STRICT;
CREATE TABLE components (
 service_id TEXT NOT NULL REFERENCES services(id),
 component_id TEXT NOT NULL CHECK(length(component_id) BETWEEN 1 AND 48 AND component_id NOT GLOB '*[^A-Za-z0-9_-]*'),
 name TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 80),
 ordinal INTEGER NOT NULL,
 conditions TEXT NOT NULL CHECK(json_valid(conditions) AND octet_length(conditions)<=262144),
 PRIMARY KEY(service_id, component_id)
) STRICT;
CREATE TABLE strategies (
 id TEXT NOT NULL PRIMARY KEY CHECK(length(id) BETWEEN 1 AND 48 AND id NOT GLOB '*[^A-Za-z0-9_-]*'),
 source TEXT NOT NULL CHECK(source IN ('builtin','user')),
 created_at INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;
CREATE TABLE strategy_revisions (
 strategy_id TEXT NOT NULL REFERENCES strategies(id),
 revision INTEGER NOT NULL CHECK(revision BETWEEN 1 AND 4294967295),
 name TEXT NOT NULL CHECK(octet_length(name) BETWEEN 1 AND 128),
 description TEXT CHECK(octet_length(description)<=1024),
 transport TEXT NOT NULL CHECK(transport IN ('tcp','udp')),
 event TEXT NOT NULL,
 steps_json TEXT NOT NULL CHECK(json_valid(steps_json) AND octet_length(steps_json)<=262144),
 schema_version INTEGER NOT NULL CHECK(schema_version=1),
 created_at INTEGER NOT NULL DEFAULT(unixepoch()),
 PRIMARY KEY(strategy_id,revision)
) STRICT;
CREATE TABLE rules (
 id TEXT NOT NULL PRIMARY KEY CHECK(length(id) BETWEEN 1 AND 48 AND id NOT GLOB '*[^A-Za-z0-9_-]*'),
 service_id TEXT NOT NULL,
 component_id TEXT NOT NULL,
 ordinal INTEGER NOT NULL,
 enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
 priority INTEGER NOT NULL CHECK(priority BETWEEN 0 AND 4294967295),
 filter TEXT NOT NULL CHECK(json_valid(filter) AND octet_length(filter)<=262144),
 exclusions TEXT CHECK(json_valid(exclusions) AND octet_length(exclusions)<=262144),
 legacy_id TEXT NOT NULL CHECK(length(legacy_id) BETWEEN 1 AND 48 AND legacy_id NOT GLOB '*[^A-Za-z0-9_-]*'),
 selected_strategy_id TEXT,
 selected_revision INTEGER,
 FOREIGN KEY(service_id,component_id) REFERENCES components(service_id,component_id),
 FOREIGN KEY(selected_strategy_id,selected_revision) REFERENCES strategy_revisions(strategy_id,revision),
 CHECK((selected_strategy_id IS NULL) = (selected_revision IS NULL))
) STRICT;
CREATE INDEX rule_usage ON rules(selected_strategy_id,selected_revision);
CREATE TABLE catalog_state (
 singleton INTEGER NOT NULL PRIMARY KEY CHECK(singleton=1),
 generation INTEGER NOT NULL CHECK(generation>=1),
 next_id INTEGER NOT NULL CHECK(next_id>=1),
 shared TEXT NOT NULL CHECK(json_valid(shared) AND octet_length(shared)<=262144)
) STRICT;
CREATE TABLE audit (
 seq INTEGER PRIMARY KEY NOT NULL,
 at INTEGER NOT NULL DEFAULT(unixepoch()),
 operation TEXT NOT NULL,
 strategy_id TEXT,
 revision INTEGER,
 binding_id TEXT,
 generation INTEGER
) STRICT;
PRAGMA user_version = 1;
