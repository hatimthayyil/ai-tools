# The archive of session files

These are the files that AI harnesses keep for their sessions, byte for byte, compressed by gzip. `ai export
--text <folder>` writes all of them to a folder as they were.

The compression is so that a search of the disk does not come across what they say. It hides nothing from
who looks: anyone who can read these files can decompress them. And gzip stores what it cannot make
smaller as it is, so a piece of text inside a picture or another binary file can be found here by a search.

Each session has a folder, and a name in it has these parts:

    session.v0.20261230T073011.123456Z.gz

- `session` is the harness's session file. Another name is that of a file beside it, such as the result of
  a tool.
- `v0` is the version. The next begins where the harness changed what it had written before.
- The time is when this file began.

A file grows at its end, as gzip files put one after another, and what is there is never changed.

## Reading a version without `ai`

If one file has the version, `gzip -dc` prints it:

    gzip -dc session_7n42dgm5tflk9n8mt7fhc7qse8/session.v0.20261230T073011.123456Z.gz | less

If several have it, the server was cut off as it wrote, and wrote that part again to the next. `gzip -dc` on
all of them then prints that part twice. The records of the kind `block` say which parts count. This takes
them from the export, in the folder `../export` unless `ai.toml` names another, and puts them together. It
needs `jq`, and is run in this folder. For a file beside the session file, put its name in place of `null`,
in quotes:

    gzip -dc ../export/records/*.jsonl.gz | jq -r '
        select(.kind == "block") | .body | . as {passage: {$span}, location: {$folder}}
        | select($span.file.session == "session_7n42dgm5tflk9n8mt7fhc7qse8"
            and $span.file.beside == null and $span.version == 0)
        | "\($span.from) \($folder.at) \($folder.length) \($folder.file)"' |
      sort -n | while read -r from at length file; do
        tail -c "+$((at + 1))" "$file" | head -c "$length"
      done | gzip -dc
