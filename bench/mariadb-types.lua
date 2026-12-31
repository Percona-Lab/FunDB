-- Statements for sysbench on tables with keys of several types and on versioned tables.
sysbench.cmdline.options = {kind={"","uuid"}, op={"","sel"}, size={"",200000}, history={"",0}}
local o = setmetatable({}, {__index=function(_,k) return sysbench.opt[k] end})
local ffi = require("ffi")
ffi.cdef[[int getpid(void);]]
local uuid
local function which() uuid = o.kind=="uuid" or o.kind=="char" or o.kind=="bin" end
local function id(i) return string.format("%08x-%04x-4000-8000-%012x", (i*2654435761)%4294967296, (i*40503)%65536, i) end
local function key(i)
  if o.kind=="bin" then return "x'"..id(i):gsub("-","").."'" end
  if uuid then return "'"..id(i).."'" end
  return tostring(i)
end
function prepare()
  which()
  local c = sysbench.sql.driver():connect()
  local t = {uuid="UUID", char="CHAR(36) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin", bin="BINARY(16)"}
  c:query("DROP TABLE IF EXISTS b_"..o.kind)
  c:query("CREATE TABLE b_"..o.kind.." (id "..(t[o.kind] or "INT").." PRIMARY KEY, k INT, pad CHAR(100), KEY (k))"..(o.kind=="versioned" and " WITH SYSTEM VERSIONING" or ""))
  for a=1,o.size,1000 do
    local v={}
    for i=a,a+999 do v[#v+1]="("..key(i)..","..(i%1000)..",'"..string.rep("x",60).."')" end
    c:query("INSERT INTO b_"..o.kind.." VALUES "..table.concat(v,","))
  end
  for h=1,o.history do for a=1,o.size,1000 do c:query("UPDATE b_"..o.kind.." SET k=k+1 WHERE id BETWEEN "..a.." AND "..(a+999)) end end
end
local n = 0
function thread_init() which() drv=sysbench.sql.driver(); con=drv:connect(); n=(os.time()%100000)*100000 end
function event()
  local t="b_"..o.kind
  local i=sysbench.rand.uniform(1,o.size)
  if o.op=="sel" then con:query("SELECT k,pad FROM "..t.." WHERE id="..key(i))
  elseif o.op=="range" then con:query("SELECT SUM(k) FROM "..t.." WHERE id BETWEEN "..i.." AND "..(i+99))
  elseif o.op=="index" then con:query("SELECT id FROM "..t.." WHERE k="..sysbench.rand.uniform(1,1000).." LIMIT 100")
  elseif o.op=="upd" then con:query("UPDATE "..t.." SET k=k+1 WHERE id="..key(i))
  elseif o.op=="pad" then con:query("UPDATE "..t.." SET pad="..sysbench.rand.uniform(1,2000000000).." WHERE id="..key(i))
  elseif o.op=="ins" then
    if uuid then
      local v = o.kind=="bin" and "UNHEX(REPLACE(UUID_v7(),'-',''))" or "UUID_v7()"
      con:query("INSERT INTO "..t.." VALUES ("..v..",1,'"..string.rep("x",60).."')")
    else
      con:query("INSERT IGNORE INTO "..t.." VALUES ("..sysbench.rand.uniform(1000000,2000000000)..",1,'"..string.rep("x",60).."')")
    end
  elseif o.op=="call" then con:query("CALL bp("..i..")")
  elseif o.op=="fun" then con:query("SELECT bf("..i..")")
  end
end
function thread_done() con:disconnect() end
