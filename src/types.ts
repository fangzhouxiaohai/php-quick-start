export interface Project {
  id: string; name: string; path: string; framework: string; document_root: string;
  rewrite_rules?:string|null;deprecation_compatibility?:boolean;workspace_root:string;frontend_path:string;frontend_script:string;frontend_proxy:string;frontend_port:number;node:string;
  php: string; nginx: string; mysql: string; redis: string; port: number;
  database: string; db_user: string; db_host: string; db_port: number; redis_port: number;
  needs_mysql: boolean; database_mode: string; database_init_file:string; needs_redis: boolean; install_composer: boolean; domain: string;
  ssl: boolean; ca: string; email: string; production: boolean; status: string; manual: boolean;
  detected: { effective_php?:string;initial_sql?:string[]; workspace?:{root:string;backend:string;frontends:any[]}; evidence?: string[]; extensions?: string[]; php_constraints?: string[]; warning?: string; entry_exists?: boolean };
}
export interface Runtime { id: string; component: string; version: string; bin: string; source: string; managed: boolean }
export interface Task { id: string; name: string; kind: string; status: string; log: string; error?: string; created_at: string; finished_at?: string }
export interface Job { id: string; name: string; kind: string; project_id: string; cron: string; timezone: string; enabled: boolean; command: string; args: string[]; timeout: number; system: boolean; next_run?: string; last_run?: string; last_result: string }
export interface Connection { id: string; name: string; host: string; port: number; username: string; database: string; tls: boolean; password?: string }
export interface Overview { platform: string; arch: string; mode: string; version: string; data_dir: string; projects: Project[]; runtimes: Runtime[]; tasks: Task[]; jobs: Job[]; certificates: any[] }
