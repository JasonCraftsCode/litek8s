permit (principal, action == Action::"inventory.reserve@1", resource);
forbid (principal, action == Action::"inventory.reserve@1", resource)
when { principal.rights.contains("prohibit") };
