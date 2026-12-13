import type { ImportBatch } from '../model';

export interface Workflow {
  id: string;
  name: string;
  library_id: string;
  library_name: string;
  folder?: string;
  import_batch_id?: string;
  batch?: ImportBatch;
  source_unavailable: boolean;
  stages: string[];
  completed: number;
  archived: boolean;
  revision: number;
  created_at: string;
  updated_at: string;
}

export type WorkDraft =
  | { mode: 'create'; library_id?: string; folder?: string; batch?: ImportBatch }
  | { mode: 'edit'; work: Workflow };

export interface WorkFormValues {
  expected_binding?: { root: string; storage_id?: string | null; source_prefix?: string };
  name: string;
  stages: string[];
  library_id: string;
  folder?: string;
  import_batch_id?: string;
}
