
-- The lines of the export, each a record, with the file that each is in. The character between the two
-- is one that JSON never holds as it is. Where gzip cannot read a file to its end, the last line of that
-- file comes out as one that is no JSON.
CREATE TEMP TABLE line (file TEXT NOT NULL, record TEXT NOT NULL);
CREATE TEMP TABLE snapshot (snapshot TEXT NOT NULL);
.mode ascii
.separator "\037" "\n"
.import --schema temp "|for file in records/*.jsonl.gz; do { gzip -dc $file || echo ' (cut off)'; } | awk -v file=$file '{ print file \"\\037\" $0 }'; done" line
.import --schema temp "|awk 1 snapshots/*.json" snapshot
.mode list
.separator " " "\n"

-- A row that says no here stops all of it.
CREATE TEMP TABLE sound (
  holds INTEGER CONSTRAINT "the export is not whole; README.md says what to do" CHECK (holds)
);

SELECT 'Not a whole record: the last line, or another, of ' || file
FROM line WHERE NOT json_valid(record) GROUP BY file;
INSERT INTO sound SELECT json_valid(record) FROM line;

