INSERT INTO record (device, sequence_number, kind, time, body)
SELECT
  record ->> 'device',
  record ->> 'sequence_number',
  record ->> 'kind',
  record ->> 'time',
  record -> 'body'
FROM line
ORDER BY 1, 2;

-- Every snapshot says how far it reached. A folder that is no export has none.
CREATE TEMP VIEW missing AS
SELECT reached.key AS device, max(reached.value) AS last
FROM snapshot, json_each(snapshot -> 'reached') AS reached
GROUP BY device
HAVING last > coalesce((SELECT max(sequence_number) FROM main.record WHERE record.device = reached.key), -1);

SELECT 'Records are missing: ' || device || ' had them up to ' || last FROM missing;
INSERT INTO sound SELECT NOT EXISTS (SELECT 1 FROM missing);
SELECT 'No snapshot is here. Is this folder an export?' WHERE NOT EXISTS (SELECT 1 FROM snapshot);
INSERT INTO sound SELECT EXISTS (SELECT 1 FROM snapshot);
