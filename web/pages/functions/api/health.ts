interface PagesEnv {
  RELAY_WORKER: { fetch(req: Request): Promise<Response> };
}

export async function onRequest(context: { request: Request; env: PagesEnv }): Promise<Response> {
  return context.env.RELAY_WORKER.fetch(context.request);
}
