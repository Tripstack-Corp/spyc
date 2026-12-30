//! The commands a script has started with `os.execute` and `io.popen` and that may still
//! run, for a question to name: Lua can't be stopped inside a call that waits for one, so
//! spyc leaves without it (#2808).

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use mlua::{Lua, Value};

/// Puts a note around Lua's own calls. A command a script reads from or writes to is over
/// once the script has closed it, as Lua waits for its end there. A call Lua refuses, by
/// raising an error at what it was given, starts nothing and isn't noted: the note would
/// outlive it.
const NOTED: &str = r"
local begins, is_over = ...
local execute, popen, close = os.execute, io.popen, io.close
local methods = getmetatable(io.stdout).__index
local method_close = methods.close
local of_file = setmetatable({}, { __mode = 'k' })

local function over(id, ...)
  if id then is_over(id) end
  return ...
end

local function opened(id, file, ...)
  if file then of_file[file] = id else is_over(id) end
  return file, ...
end

function os.execute(command)
  if type(command) ~= 'string' then return execute(command) end
  local id = begins(command)
  return over(id, execute(command))
end

function io.popen(command, ...)
  local mode = ...
  if type(command) ~= 'string' or (mode ~= nil and mode ~= 'r' and mode ~= 'w') then
    return popen(command, ...)
  end
  return opened(begins(command), popen(command, ...))
end

function io.close(file)
  if file == nil then return close() end
  return over(of_file[file], close(file))
end

function methods.close(file)
  return over(of_file[file], method_close(file))
end
";

/// Shared with the thread that runs the scripts.
#[derive(Clone, Default)]
pub struct Commands(Arc<Mutex<Noted>>);

#[derive(Default)]
struct Noted {
    next: u64,
    running: Vec<(u64, String)>,
}

impl Commands {
    fn lock(&self) -> MutexGuard<'_, Noted> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn begins(&self, command: String) -> u64 {
        let mut noted = self.lock();
        noted.next += 1;
        let id = noted.next;
        noted.running.push((id, command));
        id
    }

    fn is_over(&self, id: u64) {
        self.lock().running.retain(|(other, _)| *other != id);
    }

    /// Forget them: the script that started them has ended.
    pub fn clear(&self) {
        self.lock().running.clear();
    }

    /// Those that may still run, the first started first.
    pub fn running(&self) -> Vec<String> {
        let noted = self.lock();
        noted.running.iter().map(|(_, what)| what.clone()).collect()
    }

    /// Have the calls of `lua` that start a command note it here.
    pub fn install(&self, lua: &Lua) -> mlua::Result<()> {
        let (began, over) = (self.clone(), self.clone());
        let begins = lua.create_function(move |_, command: Value| {
            // Lua's own call says what is wrong with anything else.
            let command = match &command {
                Value::String(text) => text.to_string_lossy(),
                _ => String::new(),
            };
            Ok(began.begins(command))
        })?;
        let is_over = lua.create_function(move |_, id: u64| {
            over.is_over(id);
            Ok(())
        })?;
        lua.load(NOTED)
            .set_name("spyc")
            .call::<()>((begins, is_over))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noting() -> (Lua, Commands) {
        let (lua, commands) = (Lua::new(), Commands::default());
        commands.install(&lua).unwrap();
        (lua, commands)
    }

    #[test]
    fn a_command_is_noted_until_lua_has_seen_its_end() {
        let (lua, commands) = noting();
        lua.load("f = io.popen('echo a')").exec().unwrap();
        assert_eq!(commands.running(), ["echo a"]);
        lua.load("os.execute('true')").exec().unwrap();
        assert_eq!(
            commands.running(),
            ["echo a"],
            "one that has ended has gone"
        );
        lua.load("f:close()").exec().unwrap();
        assert_eq!(commands.running(), Vec::<String>::new());
        lua.load("io.close(io.popen('echo b'))").exec().unwrap();
        assert_eq!(commands.running(), Vec::<String>::new());
        let refused =
            "assert(not pcall(io.popen, 'true', 'no')); assert(not pcall(os.execute, {}))";
        lua.load(refused).exec().unwrap();
        assert_eq!(commands.running(), Vec::<String>::new());
    }

    /// A script gets from each call what Lua gives.
    #[test]
    fn the_calls_answer_as_luas_own() {
        let calls = "local n = function(...) return select('#', ...) end
            return table.concat({
                n(os.execute()), n(os.execute('exit 3')),
                (select(3, os.execute('exit 3'))), io.popen('echo a'):read('a'),
                n(io.popen('true')), (select(3, io.popen('exit 4'):close())),
                tostring(pcall(os.execute, {})), tostring(pcall(io.popen)),
                tostring(pcall(io.popen, 'true', 'no')), io.type(io.stdout),
            }, ' ')";
        let answers = |lua: &Lua| lua.load(calls).eval::<String>().unwrap();
        let (lua, _commands) = noting();
        assert_eq!(answers(&lua), answers(&Lua::new()));
    }
}
