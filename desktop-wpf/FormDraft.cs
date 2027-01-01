namespace DiveCrate;

// The host sends only the fields that match the current search. An earlier
// snapshot must not roll back edits already visible in the active text box.
internal sealed class FormDraft
{
    readonly Dictionary<string, (int sequence, string value)> pending = [];
    int sequence;

    public void Reset()
    {
        pending.Clear();
        sequence = 0;
    }

    public void Edit(string key, string value) => pending[key] = (++sequence, value);

    public string GetValueOrDefault(string key, string fallback) =>
        pending.TryGetValue(key, out var latest) ? latest.value : fallback;

    public bool TryGetValue(string key, out string value)
    {
        value = GetValueOrDefault(key, "");
        return pending.ContainsKey(key);
    }

    public void Acknowledge(int applied)
    {
        foreach (var item in pending)
            if (item.Value.sequence <= applied) pending.Remove(item.Key);
    }
}
