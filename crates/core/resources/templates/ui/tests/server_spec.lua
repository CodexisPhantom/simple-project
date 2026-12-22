--!nocheck
--!nolint UnknownGlobal
-- Tests for `sixm test`, which this version of sixm does not have yet. The file is not in
-- resource.toml, so no server runs it and no player gets it.
Test("the resource starts", function()
    Expect(GetCurrentResourceName()):toBe("$NAME")
end)
