@0xb8c3a5e71d2f9041;

struct EchoReq {
  id @0 :UInt64;
  payload @1 :Text;
}

struct EchoResp {
  id @0 :UInt64;
  payload @1 :Text;
  ok @2 :Bool;
}

interface Echo {
  echo @0 (req :EchoReq) -> (resp :EchoResp);
}
