import { DurableObject } from "cloudflare:workers";

type Role = "pc" | "mobile";

interface SocketAttachment {
  role: Role;
}

const ROOM_ID_PATTERN = /^[A-Za-z0-9_-]{4,64}$/;

export class RelayRoom extends DurableObject<Env> {
  async fetch(request: Request): Promise<Response> {
    if (request.headers.get("Upgrade")?.toLowerCase() !== "websocket") {
      return new Response("Expected WebSocket upgrade", { status: 426 });
    }

    const url = new URL(request.url);
    const roleParam = url.searchParams.get("role");
    if (roleParam !== "pc" && roleParam !== "mobile") {
      return new Response("Invalid role (expected pc or mobile)", { status: 400 });
    }
    const role: Role = roleParam;

    // Replace any existing socket for the same role so clients can reconnect cleanly.
    for (const existing of this.ctx.getWebSockets(role)) {
      try {
        existing.close(1000, "Replaced by new connection");
      } catch {
        // Ignore already-closed sockets
      }
    }

    const pair = new WebSocketPair();
    const [client, server] = Object.values(pair);

    this.ctx.acceptWebSocket(server, [role]);
    server.serializeAttachment({ role } satisfies SocketAttachment);

    const peerRole: Role = role === "pc" ? "mobile" : "pc";
    const peers = this.ctx.getWebSockets(peerRole);

    if (peers.length > 0) {
      this.safeSend(server, JSON.stringify({ relay: "peer_joined", role: peerRole }));
      for (const peer of peers) {
        this.safeSend(peer, JSON.stringify({ relay: "peer_joined", role }));
      }
    } else if (role === "mobile") {
      this.safeSend(server, JSON.stringify({ relay: "waiting_for_pc" }));
    }

    return new Response(null, { status: 101, webSocket: client });
  }

  webSocketMessage(ws: WebSocket, message: string | ArrayBuffer): void {
    const attachment = ws.deserializeAttachment() as SocketAttachment | null;
    if (!attachment) return;

    // Allow client heartbeat pings to keep the tunnel warm without waking the peer.
    if (typeof message === "string" && message === '{"relay":"ping"}') {
      this.safeSend(ws, '{"relay":"pong"}');
      return;
    }

    const peerRole: Role = attachment.role === "pc" ? "mobile" : "pc";
    const peers = this.ctx.getWebSockets(peerRole);
    for (const peer of peers) {
      this.safeSend(peer, message);
    }
  }

  webSocketClose(ws: WebSocket, code: number, reason: string): void {
    const attachment = ws.deserializeAttachment() as SocketAttachment | null;
    try {
      ws.close(code, reason);
    } catch {
      // Already closed
    }
    if (!attachment) return;

    const peerRole: Role = attachment.role === "pc" ? "mobile" : "pc";
    const remainingSameRole = this.ctx.getWebSockets(attachment.role).filter((s) => s !== ws);
    if (remainingSameRole.length === 0) {
      for (const peer of this.ctx.getWebSockets(peerRole)) {
        this.safeSend(peer, JSON.stringify({ relay: "peer_left", role: attachment.role }));
      }
    }
  }

  webSocketError(ws: WebSocket): void {
    this.webSocketClose(ws, 1011, "WebSocket error");
  }

  private safeSend(ws: WebSocket, data: string | ArrayBuffer): void {
    try {
      ws.send(data);
    } catch {
      // Ignore send errors on closing sockets
    }
  }
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    const url = new URL(request.url);

    if (url.pathname === "/api/health") {
      return Response.json({ ok: true, service: "phone-keyboard-relay" });
    }

    const wsMatch = url.pathname.match(/^\/ws\/room\/([^/]+)$/);
    if (wsMatch) {
      const roomId = decodeURIComponent(wsMatch[1]);
      if (!ROOM_ID_PATTERN.test(roomId)) {
        return new Response("Invalid room ID", { status: 400 });
      }
      const stub = env.RELAY_ROOM.getByName(roomId);
      return stub.fetch(request);
    }

    return env.ASSETS.fetch(request);
  },
} satisfies ExportedHandler<Env>;
