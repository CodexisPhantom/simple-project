Test("the guide walks ahead and leaves", function()
    Expect(MockEvent("tour:start", { steps = 3 })):toBe(true)
    -- The guide needs a moment for each step. An error on the way would fail this test.
    Wait(1000)
end)
