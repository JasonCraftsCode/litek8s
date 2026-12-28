permit (principal, action == Action::"inventory.reserve@1", resource)
when { principal.warehouses.contains(resource.warehouse) };
