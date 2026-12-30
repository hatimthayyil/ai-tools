-- The store of `ai`, format 1. SQLite 3.37 or later.

PRAGMA user_version = 1;

-- Every record, by the device that added it and the record's place among that device's, from 0. `time`
-- is when the device added it, in UTC. `body` is JSON whose shape `kind` tells. It is written as SQLite
-- writes JSON, without spaces between its parts, because a store rebuilt from an export has it that way.
-- It is checked inside an array, as a line of the export holds it one level down and SQLite reads 1000.
CREATE TABLE record (
  device TEXT NOT NULL,
  sequence_number INTEGER NOT NULL,
  kind TEXT NOT NULL,
  time TEXT NOT NULL,
  body TEXT NOT NULL CHECK (
    json_valid(body) AND json('[' || body || ']') = '[' || body || ']'
  ),
  PRIMARY KEY (device, sequence_number)
) STRICT;

-- This also stops INSERT OR REPLACE, which removes the row it replaces without a DELETE's trigger. That
-- row can be named by its rowid too. A table without rowids has no such second name, but it reads bodies
-- whole to find a record, and was 13 times slower to add to where one body in 100 was of 2 MB.
CREATE TRIGGER record_takes_the_next_number BEFORE INSERT ON record
WHEN NEW.sequence_number IS NOT (
  SELECT coalesce(max(sequence_number) + 1, 0) FROM record WHERE device = NEW.device
) OR EXISTS (SELECT 1 FROM record WHERE rowid = NEW.rowid)
BEGIN
  SELECT RAISE(ABORT, 'a record takes the next sequence number of its device');
END;

-- A rowid that SQLite gives is 1 or more. In the trigger above, one of -1 stands for none given yet, so a
-- record with that one would stop every later one.
CREATE TRIGGER record_has_a_usual_rowid AFTER INSERT ON record
WHEN NEW.rowid < 1
BEGIN
  SELECT RAISE(ABORT, 'a record takes the rowid that SQLite gives it');
END;

CREATE TRIGGER record_is_never_changed BEFORE UPDATE ON record
BEGIN
  SELECT RAISE(ABORT, 'a record is never changed');
END;

CREATE TRIGGER record_is_never_removed BEFORE DELETE ON record
BEGIN
  SELECT RAISE(ABORT, 'a record is never removed');
END;

-- The device that this store adds records as, and the place it does so in. It is no record: it is true
-- of this file where it is, not of what the file holds. A store in another place takes a new device.
CREATE TABLE own_device (
  one INTEGER PRIMARY KEY CHECK (one = 1),
  id TEXT NOT NULL,
  place TEXT NOT NULL
) STRICT;
