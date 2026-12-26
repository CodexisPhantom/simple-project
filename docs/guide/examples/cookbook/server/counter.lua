-- A number that is still there after a restart. Stored values are text.
local visits = tonumber(GetResourceKvp("visits")) or 0

RegisterCommand("visit", function()
    visits += 1
    SetResourceKvp("visits", tostring(visits))
    print(`visit number {visits}`)
end)
