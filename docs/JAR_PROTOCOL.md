# The jar

A `spyc-jar` holds one tab's program and its terminal and outlives spyc. Its
pages:

- [Requirements](architecture/jars/requirements.md): the principles, the use
  cases and R1 to R34, each with its verdict.
- [Lifetime](architecture/jars/lifetime.md): what a jar keeps, what it does
  with no owner, detaching, attaching and quitting.
- [Who may connect](architecture/jars/security.md): the roles, the threat
  model, sharing and fuzzing.
- [Version 1, byte for byte](architecture/jars/wire-v1.md): what is frozen,
  upgrades, a jar's record and its time limits.
- [Decisions and history](architecture/jars/decisions.md): how version 1 was
  frozen and decisions A to N.
