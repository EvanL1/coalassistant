import { apiJson } from "./http";
import type { AssaySummary } from "./AssayTable";

export const loadAssays = () => apiJson<AssaySummary[]>("/api/coal-assays");
