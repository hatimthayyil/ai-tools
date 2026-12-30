# An export of the store of `ai`

`ai` keeps its records in an SQLite database. These files hold every one of them as text, compressed by
gzip. Neither reading them nor rebuilding the database needs `ai`.

- `records/<device>.jsonl.gz`: the records that one device added, one on each line, in the order it
  added them. New records go at the end, as gzip files put one after another, which `gzip` reads as
  one; what is there is never changed. Where the last of these was cut short, the next snapshot puts a
  whole one in its place.
- `snapshots/<time>.json`: how far the export reached at that time, in UTC.
- `rebuild.sql`: rebuilds the database.
- `ai-export.lock`: marks this folder as an export. `ai` holds it while it writes here.

## Reading the records

`gzip -dc` prints what a file holds:

    gzip -dc records/device_7n42dgm5tflk9n8mt7fhc7qse8.jsonl.gz | less

`ai export --text <folder>` writes all of them to a folder as plain text.

What harnesses wrote is not all here. The records of the kind `block` say which session files, and which
bytes of them, are in the folder `archive` of the data folder, `~/.ai`. Keep that folder with this one.

## A record

A line is a JSON object in UTF-8:

| Field | What it is |
|---|---|
| `device` | The id of the device that added the record. |
| `sequence_number` | The record's place among those of its device: 0, 1, 2 and so on, without gaps. |
| `kind` | What kind of record it is. |
| `time` | When the device added it, in UTC. |
| `body` | What it says: JSON, whose shape the kind tells. |

## A snapshot

`reached` gives the last sequence number of each device:

    {"time":"2026-12-29T23:10:00.123456789Z","reached":{"device_7n42dgm5tflk9n8mt7fhc7qse8":41}}

The store at that time is the lines of each device up to that number. Numbers start at 0, so here they
are the first 42:

    gzip -dc records/device_7n42dgm5tflk9n8mt7fhc7qse8.jsonl.gz | head -n 42

## Rebuilding the database

In a copy of this folder, with SQLite's own `sqlite3`, 3.38 or later, `gzip` and `awk`:

    sqlite3 store.db < rebuild.sql

It ends with an error, and makes no database, if a file or a line is not whole or if a record is missing
that a snapshot reached. If a file was cut short, as "unexpected end of file" says, take out what can
still be read of it in the copy:

    cd records
    gzip -dc device_7n42dgm5tflk9n8mt7fhc7qse8.jsonl.gz | awk 1 > device_7n42dgm5tflk9n8mt7fhc7qse8.jsonl
    tail -n 1 device_7n42dgm5tflk9n8mt7fhc7qse8.jsonl

`awk 1` gives the last line its line break back where that was cut off. If that line does not end in `}`,
it is not whole: take it off with the first of these. Then compress the rest, and begin again with no
`store.db`:

    sed -i '$d' device_7n42dgm5tflk9n8mt7fhc7qse8.jsonl
    gzip -f device_7n42dgm5tflk9n8mt7fhc7qse8.jsonl

Put the new file in this folder too. What the old one had after it is lost, and `ai` takes no more
snapshots into a file that holds more than the store.

The new `store.db` holds the same records. To use it with `ai`:

1. Stop the server: `ai server stop`.
2. Move `store.db`, `store.db-wal` and `store.db-shm`, those that are there, out of the data folder,
   `~/.ai`. Move them together: the second holds the latest changes of the first, and SQLite would put
   them into another `store.db`.
3. Put the new `store.db` there.

What the store adds from then on it adds as a new device.
