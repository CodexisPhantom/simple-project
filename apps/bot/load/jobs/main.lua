local done = 0

for job = 1, 50 do
    CreateThread(function()
        while true do
            Wait(100 + job)
            done = done + 1
        end
    end)
end

local function again()
    done = done + 1
    SetTimeout(250, again)
end

for _ = 1, 20 do
    SetTimeout(250, again)
end
