import React from 'react';
import {createRoot} from 'react-dom/client';
import {BrowserRouter, Routes, Route, Link} from 'react-router';
import WealthComparison from '../../src/components/WealthComparison';
import WealthComparisonSettings from '../../src/components/WealthComparisonSettings';
import '../../src/App.css';
createRoot(document.getElementById('root')!).render(<BrowserRouter><main style={{maxWidth:1000,margin:'30px auto',padding:20}}><h1>My Finances · preview</h1><Routes><Route path="/" element={<WealthComparison total={525000}/>}/><Route path="/settings" element={<><Link to="/">Back to dashboard</Link><WealthComparisonSettings/></>}/></Routes></main></BrowserRouter>);
