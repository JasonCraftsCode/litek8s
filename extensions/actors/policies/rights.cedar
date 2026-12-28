permit (principal, action == Action::"inventory.reserve@1", resource)
when { principal.rights.contains(context.check) };
