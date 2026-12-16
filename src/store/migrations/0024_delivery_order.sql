-- Schema v24: let recovery seek attempts and the router merge waiting destinations
-- with event_deliveries_retry in (event_id, destination) order. Spell the two states
-- as alternatives so SQLite can match either equality to the partial index.
DROP INDEX event_deliveries_open;
CREATE INDEX event_deliveries_open ON event_deliveries (state, event_id, destination)
    WHERE state = 'waiting' OR state = 'attempting';
